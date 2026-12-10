//! Robin Windows Desktop sender application.
//! Wires `robin-capture-win` (WASAPI Loopback) -> `robin-transport` (TCP + custom UDP)
//! + `robin-discovery` (mDNS + UDP beacon) + `robin-ui` (Liquid Glass Rune UI)
//! with bidirectional `AppSpec::poll` state sync and config persistence.

mod platform_win;

use robin_capture_win::{CaptureConfig, CaptureEvent, start_system_loopback};
use robin_discovery::HostAdvertiser;
use robin_protocol::{DEFAULT_DISCOVERY_UDP_PORT, DEFAULT_UDP_PORT};
use robin_state::{RobinConfig, StateStore};
use robin_transport::{RobinServer, ServerEvent};
use robin_ui::{DeviceItem, RobinUiAction, RobinUiState, StreamStatus, UiPlatform, robin_view};
use rune::{AppSpec, Tx};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Mutex, OnceLock};
use tokio::sync::mpsc;
use tracing::info;

enum DesktopEvent {
    Server(ServerEvent),
    Capture(CaptureEvent),
}

struct DesktopBridge {
    action_tx: mpsc::UnboundedSender<RobinUiAction>,
    event_rx: Mutex<std::sync::mpsc::Receiver<DesktopEvent>>,
}

static INITIAL_CONFIG: OnceLock<RobinConfig> = OnceLock::new();
static BRIDGE: OnceLock<DesktopBridge> = OnceLock::new();

fn initial_ui_state() -> RobinUiState {
    let cfg = INITIAL_CONFIG.get().cloned().unwrap_or_default();
    RobinUiState {
        platform: UiPlatform::Desktop,
        local_device_name: cfg.device_name,
        status: StreamStatus::Discovering,
        codec: cfg.codec,
        buffer_profile: cfg.buffer_profile,
        muted: cfg.muted,
        auto_reconnect: cfg.auto_reconnect,
        auto_resume: cfg.auto_resume_on_restart,
        launch_on_startup: cfg.launch_on_startup,
        ..Default::default()
    }
}

/// Rune per-frame poll hook: forwards UI actions to Tokio backend and applies live backend events.
fn poll_backend(state: &mut RobinUiState, _dt: f64, _tx: &mut Tx) -> bool {
    let Some(bridge) = BRIDGE.get() else {
        return false;
    };

    let mut dirty = false;

    for action in state.drain_actions() {
        let _ = bridge.action_tx.send(action);
        dirty = true;
    }

    if let Ok(rx) = bridge.event_rx.try_lock() {
        while let Ok(ev) = rx.try_recv() {
            dirty = true;
            match ev {
                DesktopEvent::Capture(CaptureEvent::DeviceActive { name }) => {
                    state.active_output_device = name;
                }
                DesktopEvent::Capture(CaptureEvent::DeviceReacquiring { .. }) => {
                    state.active_output_device = "Switching audio output…".into();
                }
                DesktopEvent::Server(ServerEvent::ClientConnected {
                    device_id,
                    device_name,
                    peer_addr,
                }) => {
                    state.status = StreamStatus::Streaming;
                    if let Some(existing) = state.devices.iter_mut().find(|d| d.device_id == device_id) {
                        existing.connected = true;
                        existing.address = peer_addr.ip().to_string();
                    } else {
                        state.devices.push(DeviceItem {
                            device_id,
                            name: device_name,
                            address: peer_addr.ip().to_string(),
                            connected: true,
                        });
                    }
                }
                DesktopEvent::Server(ServerEvent::ClientDisconnected { device_id }) => {
                    for dev in &mut state.devices {
                        if dev.device_id == device_id {
                            dev.connected = false;
                        }
                    }
                    if !state.devices.iter().any(|d| d.connected) {
                        state.status = StreamStatus::Discovering;
                    }
                }
                DesktopEvent::Server(ServerEvent::AudioLevel { rms, .. }) => {
                    state.set_audio_level(rms);
                }
                DesktopEvent::Server(ServerEvent::CodecChanged(codec)) => {
                    state.codec = codec;
                }
            }
        }
    }

    dirty
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter("info,robin=debug")
        .init();

    let store = StateStore::open_default().expect("failed to resolve Robin config path");
    let cfg = store.load_or_create().expect("failed to load Robin config");
    let _ = INITIAL_CONFIG.set(cfg.clone());
    info!(
        "Starting Robin Desktop '{}' (device_id={})",
        cfg.device_name, cfg.device_id
    );

    let (action_tx, mut action_rx) = mpsc::unbounded_channel::<RobinUiAction>();
    let (ui_ev_tx, ui_ev_rx) = std::sync::mpsc::channel::<DesktopEvent>();
    let _ = BRIDGE.set(DesktopBridge {
        action_tx,
        event_rx: Mutex::new(ui_ev_rx),
    });

    // Background Tokio runtime owns WASAPI capture, mDNS/UDP discovery, and TCP/UDP streaming.
    let mut bg_cfg = cfg.clone();
    std::thread::Builder::new()
        .name("robin-runtime".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("failed to build Tokio runtime");
            rt.block_on(async move {
                let (audio_tx, audio_rx) = mpsc::channel::<Vec<f32>>(64);
                let (cap_ev_tx, mut cap_ev_rx) = mpsc::unbounded_channel::<CaptureEvent>();
                let _capture = start_system_loopback(CaptureConfig::default(), audio_tx, Some(cap_ev_tx))
                    .expect("failed to start WASAPI loopback");

                let mut server = RobinServer::start(
                    bg_cfg.device_id,
                    bg_cfg.device_name.clone(),
                    SocketAddr::from((Ipv4Addr::UNSPECIFIED, bg_cfg.control_port)),
                    DEFAULT_UDP_PORT,
                    audio_rx,
                )
                .await
                .expect("failed to start RobinServer");

                server.set_muted(bg_cfg.muted);
                let mut srv_events = server.take_events().expect("server events rx");

                let _advertiser = HostAdvertiser::start(
                    bg_cfg.device_id,
                    bg_cfg.device_name.clone(),
                    server.control_addr().port(),
                    server.udp_port(),
                    DEFAULT_DISCOVERY_UDP_PORT,
                )
                .await
                .expect("failed to start HostAdvertiser");

                info!(
                    "Robin Desktop listening on TCP {} / UDP {}",
                    server.control_addr(),
                    server.udp_port()
                );

                // Forward server + capture events to UI thread.
                let ui_ev_tx_cap = ui_ev_tx.clone();
                tokio::spawn(async move {
                    while let Some(ev) = cap_ev_rx.recv().await {
                        let _ = ui_ev_tx_cap.send(DesktopEvent::Capture(ev));
                    }
                });
                tokio::spawn(async move {
                    while let Some(ev) = srv_events.recv().await {
                        let _ = ui_ev_tx.send(DesktopEvent::Server(ev));
                    }
                });

                // Process UI actions and persist config updates.
                let mut streaming_on = true;
                while let Some(action) = action_rx.recv().await {
                    match action {
                        RobinUiAction::ToggleStream => {
                            streaming_on = !streaming_on;
                            server.set_streaming_enabled(streaming_on);
                        }
                        RobinUiAction::ToggleMute(m) => {
                            bg_cfg.muted = m;
                            server.set_muted(m);
                            let _ = store.save(&bg_cfg);
                        }
                        RobinUiAction::SwitchCodec(c) => {
                            bg_cfg.codec = c;
                            let _ = store.save(&bg_cfg);
                        }
                        RobinUiAction::SetBufferProfile(p) => {
                            bg_cfg.buffer_profile = p;
                            let _ = store.save(&bg_cfg);
                        }
                        RobinUiAction::ToggleAutoReconnect(v) => {
                            bg_cfg.auto_reconnect = v;
                            let _ = store.save(&bg_cfg);
                        }
                        RobinUiAction::ToggleAutoResume(v) => {
                            bg_cfg.auto_resume_on_restart = v;
                            let _ = store.save(&bg_cfg);
                        }
                        RobinUiAction::ToggleLaunchOnStartup(v) => {
                            bg_cfg.launch_on_startup = v;
                            platform_win::set_launch_on_startup(v);
                            let _ = store.save(&bg_cfg);
                        }
                        RobinUiAction::SelectDevice(_) => {}
                    }
                }
            });
        })
        .expect("failed to spawn Robin runtime thread");

    rune::run(AppSpec::<RobinUiState> {
        poll: Some(poll_backend),
        scenes: &[("streaming", |s| {
            s.status = StreamStatus::Streaming;
            s.rtt_ms = 6.4;
            s.jitter_ms = 1.2;
            s.loss_percent = 0.02;
            s.set_audio_level(0.76);
            s.devices.push(DeviceItem {
                device_id: uuid::Uuid::nil(),
                name: "Pixel 9 Pro".into(),
                address: "192.168.1.88".into(),
                connected: true,
            });
        })],
        ..AppSpec::new("Robin", (420.0, 780.0), initial_ui_state, robin_view)
    });
}
