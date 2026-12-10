//! Robin Windows Desktop sender application.
//! Wires `robin-capture-win` (WASAPI Loopback) -> `robin-transport` (TCP + custom UDP)
//! + `robin-discovery` (mDNS + UDP beacon) + `robin-ui` (Liquid Glass Rune UI).

use robin_capture_win::{CaptureConfig, start_system_loopback};
use robin_discovery::HostAdvertiser;
use robin_protocol::{DEFAULT_DISCOVERY_UDP_PORT, DEFAULT_UDP_PORT};
use robin_state::{RobinConfig, StateStore};
use robin_transport::RobinServer;
use robin_ui::{RobinUiState, StreamStatus, UiPlatform, robin_view};
use rune::AppSpec;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::OnceLock;
use tokio::sync::mpsc;
use tracing::info;

static INITIAL_CONFIG: OnceLock<RobinConfig> = OnceLock::new();

fn initial_ui_state() -> RobinUiState {
    let cfg = INITIAL_CONFIG.get().cloned().unwrap_or_default();
    RobinUiState {
        platform: UiPlatform::Desktop,
        local_device_name: cfg.device_name,
        status: StreamStatus::Discovering,
        codec: cfg.codec,
        buffer_profile: cfg.buffer_profile,
        auto_reconnect: cfg.auto_reconnect,
        auto_resume: cfg.auto_resume_on_restart,
        ..Default::default()
    }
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

    // Background Tokio runtime owns WASAPI capture, mDNS/UDP discovery, and TCP/UDP streaming.
    let bg_cfg = cfg.clone();
    std::thread::Builder::new()
        .name("robin-runtime".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("failed to build Tokio runtime");
            rt.block_on(async move {
                let (audio_tx, audio_rx) = mpsc::channel::<Vec<f32>>(64);
                let _capture = start_system_loopback(CaptureConfig::default(), audio_tx)
                    .expect("failed to start WASAPI loopback");

                let server = RobinServer::start(
                    bg_cfg.device_id,
                    bg_cfg.device_name.clone(),
                    SocketAddr::from((Ipv4Addr::UNSPECIFIED, bg_cfg.control_port)),
                    DEFAULT_UDP_PORT,
                    audio_rx,
                )
                .await
                .expect("failed to start RobinServer");

                let _advertiser = HostAdvertiser::start(
                    bg_cfg.device_id,
                    bg_cfg.device_name,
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
                std::future::pending::<()>().await;
            });
        })
        .expect("failed to spawn Robin runtime thread");

    rune::run(AppSpec::<RobinUiState> {
        scenes: &[("streaming", |s| {
            s.status = StreamStatus::Streaming;
            s.rtt_ms = 6.4;
            s.jitter_ms = 1.2;
            s.audio_level = 0.68;
        })],
        ..AppSpec::new("Robin", (420.0, 680.0), initial_ui_state, robin_view)
    });
}
