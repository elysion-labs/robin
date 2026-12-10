//! Robin Android receiver library (cdylib + rlib).
//! Coordinates the auto-reconnect supervisor, LAN discovery, custom UDP audio receiver,
//! Oboe low-latency output sink, Rune Mobile Liquid Glass UI, and Kotlin JNI hooks.

mod audio_out;
mod jni_bridge;

use audio_out::AudioOutputSink;
use robin_discovery::{DiscoveryEvent, HostBrowser};
use robin_protocol::{AudioStreamSpec, DEFAULT_DISCOVERY_UDP_PORT};
use robin_state::{LastPeer, RobinConfig, StateStore};
use robin_transport::{RobinClient, reconnect_backoff};
use robin_ui::{RobinUiState, StreamStatus, UiPlatform, robin_view};
use rune::AppSpec;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use tokio::sync::{mpsc, watch};
use tracing::{info, warn};
use uuid::Uuid;

struct AndroidRuntime {
    _rt: tokio::runtime::Runtime,
    audio_out: Arc<AudioOutputSink>,
    network_poke_tx: watch::Sender<u64>,
    shutdown_tx: watch::Sender<bool>,
}

static RUNTIME: OnceLock<AndroidRuntime> = OnceLock::new();

/// Build the Rune `AppSpec` for the Android Mobile Liquid Glass UI.
pub fn mobile_app_spec() -> AppSpec<RobinUiState> {
    AppSpec::new("Robin", (390.0, 844.0), mobile_initial_state, robin_view)
}

fn mobile_initial_state() -> RobinUiState {
    RobinUiState {
        platform: UiPlatform::Mobile,
        local_device_name: "Robin Mobile".into(),
        active_output_device: "Android Oboe Low-Latency".into(),
        status: StreamStatus::Discovering,
        ..Default::default()
    }
}

/// Initialize the Robin Android background audio engine and auto-resume if enabled.
pub fn init_engine(config_dir: PathBuf) {
    let _ = RUNTIME.get_or_init(|| {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("failed to build Android Tokio runtime");
        let audio_out = Arc::new(AudioOutputSink::new());
        let (network_poke_tx, network_poke_rx) = watch::channel(0u64);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let sink_ref = audio_out.clone();
        rt.spawn(async move {
            run_reconnect_supervisor(config_dir, sink_ref, network_poke_rx, shutdown_rx).await;
        });

        AndroidRuntime {
            _rt: rt,
            audio_out,
            network_poke_tx,
            shutdown_tx,
        }
    });
}

/// Called by Kotlin `ConnectivityManager.NetworkCallback` whenever Wi-Fi becomes available.
pub fn on_network_available() {
    if let Some(rt) = RUNTIME.get() {
        let next = rt.network_poke_tx.borrow().wrapping_add(1);
        let _ = rt.network_poke_tx.send(next);
    }
}

/// Called by Kotlin `AudioDeviceCallback` when headphones/Bluetooth devices change.
pub fn on_audio_route_changed() {
    if let Some(rt) = RUNTIME.get() {
        info!("Android audio route changed; rebuilding Oboe stream");
        rt.audio_out.restart_stream();
    }
}

/// Called by Kotlin `AudioManager.OnAudioFocusChangeListener` (e.g. incoming phone call).
pub fn on_audio_focus_changed(has_focus: bool) {
    if let Some(rt) = RUNTIME.get() {
        rt.audio_out.set_muted(!has_focus);
    }
}

/// Called by Kotlin `RobinStreamService.onDestroy()` to stop streaming cleanly.
pub fn shutdown_engine() {
    if let Some(rt) = RUNTIME.get() {
        let _ = rt.shutdown_tx.send(true);
    }
}

async fn run_reconnect_supervisor(
    config_dir: PathBuf,
    audio_out: Arc<AudioOutputSink>,
    mut network_poke_rx: watch::Receiver<u64>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let store = StateStore::at_path(config_dir.join("config.json"));
    let mut cfg: RobinConfig = store.load_or_create().unwrap_or_default();

    let browser = match HostBrowser::start(cfg.device_id, DEFAULT_DISCOVERY_UDP_PORT).await {
        Ok(b) => b,
        Err(e) => {
            warn!("Robin Android discovery failed to start: {e}");
            return;
        }
    };
    let mut disc_rx = browser.subscribe();

    let mut attempt: u32 = 0;

    loop {
        if *shutdown_rx.borrow() {
            break;
        }

        let target: Option<(Uuid, String, SocketAddr)> = if cfg.auto_resume_on_restart {
            if let Some(ref peer) = cfg.last_peer {
                if attempt == 0 {
                    Some((
                        peer.device_id,
                        peer.device_name.clone(),
                        SocketAddr::new(peer.last_ip, peer.control_port),
                    ))
                } else {
                    resolve_via_discovery(&mut disc_rx, Some(peer.device_id)).await
                }
            } else {
                resolve_via_discovery(&mut disc_rx, None).await
            }
        } else {
            resolve_via_discovery(&mut disc_rx, None).await
        };

        let Some((peer_id, peer_name, addr)) = target else {
            tokio::select! {
                _ = shutdown_rx.changed() => break,
                _ = network_poke_rx.changed() => { attempt = 0; }
                _ = tokio::time::sleep(reconnect_backoff(attempt)) => { attempt = attempt.saturating_add(1); }
            }
            continue;
        };

        let (pcm_tx, mut pcm_rx) = mpsc::channel::<Vec<f32>>(64);
        let sink = audio_out.clone();
        let playback_task = tokio::spawn(async move {
            while let Some(samples) = pcm_rx.recv().await {
                sink.push_samples(&samples);
            }
        });

        let spec = AudioStreamSpec {
            sample_rate: 48_000,
            channels: 2,
            codec: cfg.codec,
        };

        match RobinClient::connect(
            addr,
            cfg.device_id,
            cfg.device_name.clone(),
            spec,
            cfg.buffer_profile,
            pcm_tx,
        )
        .await
        {
            Ok(client) => {
                info!("Robin Android connected to '{peer_name}' at {addr}");
                attempt = 0;
                cfg.last_peer = Some(LastPeer {
                    device_id: peer_id,
                    device_name: peer_name,
                    last_ip: addr.ip(),
                    control_port: addr.port(),
                    was_streaming: true,
                });
                let _ = store.save(&cfg);

                let mut tick = tokio::time::interval(std::time::Duration::from_millis(500));
                loop {
                    tokio::select! {
                        _ = shutdown_rx.changed() => {
                            client.disconnect().await;
                            break;
                        }
                        _ = tick.tick() => {
                            if !client.is_alive() {
                                warn!("Robin link dropped; entering auto-reconnect");
                                break;
                            }
                        }
                    }
                }
            }
            Err(e) => {
                warn!("Robin connect to {addr} failed (attempt {attempt}): {e}");
                attempt = attempt.saturating_add(1);
                tokio::select! {
                    _ = shutdown_rx.changed() => break,
                    _ = network_poke_rx.changed() => { attempt = 0; }
                    _ = tokio::time::sleep(reconnect_backoff(attempt)) => {}
                }
            }
        }

        playback_task.abort();
        if !cfg.auto_reconnect {
            break;
        }
    }

    browser.stop();
}

async fn resolve_via_discovery(
    disc_rx: &mut tokio::sync::broadcast::Receiver<DiscoveryEvent>,
    preferred_id: Option<Uuid>,
) -> Option<(Uuid, String, SocketAddr)> {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if let Ok(DiscoveryEvent::Found(host)) = disc_rx.recv().await {
                if preferred_id.is_none() || preferred_id == Some(host.device_id) {
                    return Some((
                        host.device_id,
                        host.device_name,
                        SocketAddr::new(host.ip, host.control_port),
                    ));
                }
            }
        }
    })
    .await
    .ok()
    .flatten()
}
