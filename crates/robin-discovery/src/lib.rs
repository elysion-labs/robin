//! Dual-channel LAN device discovery for Robin:
//! 1. mDNS / DNS-SD (`_robin-audio._tcp.local.`) for zero-config standard discovery.
//! 2. Lightweight UDP broadcast probe/beacon fallback for routers or mobile power modes
//!    where mDNS multicast is delayed or filtered.

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use robin_protocol::{DEFAULT_DISCOVERY_UDP_PORT, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::net::UdpSocket;
use tokio::sync::broadcast;
use tracing::{debug, warn};
use uuid::Uuid;

pub const MDNS_SERVICE_TYPE: &str = "_robin-audio._tcp.local.";

#[derive(Debug, Error)]
pub enum DiscoveryError {
    #[error("mDNS error: {0}")]
    Mdns(#[from] mdns_sd::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredHost {
    pub device_id: Uuid,
    pub device_name: String,
    pub ip: IpAddr,
    pub control_port: u16,
    pub udp_port: u16,
    pub last_seen: Instant,
}

#[derive(Debug, Clone)]
pub enum DiscoveryEvent {
    Found(DiscoveredHost),
    Removed(Uuid),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum BeaconMessage {
    Probe { requester_id: Uuid },
    Announce {
        device_id: Uuid,
        device_name: String,
        control_port: u16,
        udp_port: u16,
        protocol_version: u8,
    },
}

/// Runs on the PC (Windows) side: advertises via mDNS and answers UDP broadcast probes.
pub struct HostAdvertiser {
    mdns: Option<ServiceDaemon>,
    service_fullname: Option<String>,
    shutdown_tx: tokio::sync::watch::Sender<bool>,
}

impl HostAdvertiser {
    pub async fn start(
        device_id: Uuid,
        device_name: String,
        control_port: u16,
        udp_port: u16,
        discovery_udp_port: u16,
    ) -> Result<Self, DiscoveryError> {
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);

        // 1. Start mDNS advertiser (best-effort; UDP beacon still works if mDNS fails).
        let (mdns, service_fullname) = match ServiceDaemon::new() {
            Ok(daemon) => {
                let instance = format!("robin-{}", &device_id.to_string()[..8]);
                let host_name = format!("{instance}.local.");
                let mut props = HashMap::new();
                props.insert("device_id".to_string(), device_id.to_string());
                props.insert("name".to_string(), device_name.clone());
                props.insert("udp_port".to_string(), udp_port.to_string());
                props.insert("ver".to_string(), PROTOCOL_VERSION.to_string());

                match ServiceInfo::new(
                    MDNS_SERVICE_TYPE,
                    &instance,
                    &host_name,
                    "",
                    control_port,
                    Some(props),
                ) {
                    Ok(info) => {
                        let fullname = info.get_fullname().to_string();
                        let info = info.enable_addr_auto();
                        if let Err(e) = daemon.register(info) {
                            warn!("mDNS register failed (falling back to UDP beacon): {e}");
                            (Some(daemon), None)
                        } else {
                            (Some(daemon), Some(fullname))
                        }
                    }
                    Err(e) => {
                        warn!("mDNS ServiceInfo error: {e}");
                        (Some(daemon), None)
                    }
                }
            }
            Err(e) => {
                warn!("mDNS daemon unavailable (falling back to UDP beacon): {e}");
                (None, None)
            }
        };

        // 2. Start UDP broadcast probe responder.
        let bind_addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, discovery_udp_port));
        let socket = UdpSocket::bind(bind_addr).await?;
        socket.set_broadcast(true)?;

        let announce = BeaconMessage::Announce {
            device_id,
            device_name,
            control_port,
            udp_port,
            protocol_version: PROTOCOL_VERSION,
        };
        let announce_bytes = serde_json::to_vec(&announce).unwrap_or_default();

        tokio::spawn(async move {
            let mut buf = [0u8; 1024];
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => break,
                    res = socket.recv_from(&mut buf) => {
                        if let Ok((len, src)) = res {
                            if let Ok(BeaconMessage::Probe { .. }) = serde_json::from_slice(&buf[..len]) {
                                let _ = socket.send_to(&announce_bytes, src).await;
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            mdns,
            service_fullname,
            shutdown_tx,
        })
    }

    pub fn stop(self) {
        let _ = self.shutdown_tx.send(true);
        if let (Some(mdns), Some(fullname)) = (self.mdns, self.service_fullname) {
            let _ = mdns.unregister(&fullname);
            let _ = mdns.shutdown();
        }
    }
}

/// Runs on the Mobile (Android) side: listens to mDNS and periodically sends UDP broadcast probes.
pub struct HostBrowser {
    events_tx: broadcast::Sender<DiscoveryEvent>,
    shutdown_tx: tokio::sync::watch::Sender<bool>,
}

impl HostBrowser {
    pub async fn start(
        requester_id: Uuid,
        discovery_udp_port: u16,
    ) -> Result<Self, DiscoveryError> {
        let (events_tx, _) = broadcast::channel(64);
        let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);

        // 1. mDNS browser task (best-effort).
        if let Ok(mdns) = ServiceDaemon::new() {
            if let Ok(receiver) = mdns.browse(MDNS_SERVICE_TYPE) {
                let tx = events_tx.clone();
                let mut rx_stop = shutdown_rx.clone();
                tokio::spawn(async move {
                    loop {
                        if *rx_stop.borrow() {
                            break;
                        }
                        let recv = receiver.clone();
                        let evt = tokio::task::spawn_blocking(move || {
                            recv.recv_timeout(Duration::from_millis(300))
                        })
                        .await;
                        match evt {
                            Ok(Ok(ServiceEvent::ServiceResolved(info))) => {
                                if let Some(host) = parse_mdns_info(&info) {
                                    let _ = tx.send(DiscoveryEvent::Found(host));
                                }
                            }
                            Ok(Ok(_)) | Ok(Err(_)) => {}
                            Err(_) => break,
                        }
                        if rx_stop.has_changed().unwrap_or(false) && *rx_stop.borrow_and_update() {
                            break;
                        }
                    }
                    let _ = mdns.shutdown();
                });
            }
        }

        // 2. UDP broadcast probe + listener task.
        let socket = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))).await?;
        socket.set_broadcast(true)?;
        let tx = events_tx.clone();
        let mut rx_stop = shutdown_rx.clone();
        let probe_bytes = serde_json::to_vec(&BeaconMessage::Probe { requester_id }).unwrap_or_default();
        let bcast_target = SocketAddr::from((Ipv4Addr::BROADCAST, discovery_udp_port));
        let loopback_target = SocketAddr::from((Ipv4Addr::LOCALHOST, discovery_udp_port));

        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(2));
            let mut buf = [0u8; 1024];
            loop {
                tokio::select! {
                    _ = rx_stop.changed() => break,
                    _ = interval.tick() => {
                        let _ = socket.send_to(&probe_bytes, bcast_target).await;
                        let _ = socket.send_to(&probe_bytes, loopback_target).await;
                    }
                    res = socket.recv_from(&mut buf) => {
                        if let Ok((len, src)) = res {
                            if let Ok(BeaconMessage::Announce {
                                device_id,
                                device_name,
                                control_port,
                                udp_port,
                                protocol_version,
                            }) = serde_json::from_slice(&buf[..len])
                            {
                                if protocol_version == PROTOCOL_VERSION {
                                    debug!("UDP discovery found {device_name} at {}", src.ip());
                                    let _ = tx.send(DiscoveryEvent::Found(DiscoveredHost {
                                        device_id,
                                        device_name,
                                        ip: src.ip(),
                                        control_port,
                                        udp_port,
                                        last_seen: Instant::now(),
                                    }));
                                }
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            events_tx,
            shutdown_tx,
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DiscoveryEvent> {
        self.events_tx.subscribe()
    }

    pub fn default_port() -> u16 {
        DEFAULT_DISCOVERY_UDP_PORT
    }

    pub fn stop(self) {
        let _ = self.shutdown_tx.send(true);
    }
}

fn parse_mdns_info(info: &ServiceInfo) -> Option<DiscoveredHost> {
    let device_id_str = info.get_property_val_str("device_id")?;
    let device_id = Uuid::parse_str(device_id_str).ok()?;
    let device_name = info
        .get_property_val_str("name")
        .unwrap_or("Robin PC")
        .to_string();
    let udp_port = info
        .get_property_val_str("udp_port")
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(robin_protocol::DEFAULT_UDP_PORT);
    // Prefer IPv4 address for LAN stability.
    let ip = info
        .get_addresses_v4()
        .into_iter()
        .next()
        .map(|ip| IpAddr::V4(*ip))
        .or_else(|| info.get_addresses().iter().next().copied())?;

    Some(DiscoveredHost {
        device_id,
        device_name,
        ip,
        control_port: info.get_port(),
        udp_port,
        last_seen: Instant::now(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn udp_discovery_finds_local_advertiser() {
        let host_id = Uuid::new_v4();
        let port = 49231;
        let advertiser =
            HostAdvertiser::start(host_id, "Robin-PC-Test".into(), 48120, 48121, port)
                .await
                .unwrap();

        let browser = HostBrowser::start(Uuid::new_v4(), port).await.unwrap();
        let mut rx = browser.subscribe();

        let found = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Ok(DiscoveryEvent::Found(host)) = rx.recv().await {
                    if host.device_id == host_id {
                        return host;
                    }
                }
            }
        })
        .await
        .expect("should discover local host via UDP beacon");

        assert_eq!(found.device_name, "Robin-PC-Test");
        assert_eq!(found.control_port, 48120);

        browser.stop();
        advertiser.stop();
    }
}
