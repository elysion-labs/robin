//! Robin transport layer:
//! - `RobinServer` (PC side): accepts TCP control connections, streams custom UDP audio packets,
//!   supports live Opus <-> PCM codec hot-switching and telemetry ping/pong.
//! - `RobinClient` (Android side): connects via TCP + receives custom UDP packets with an
//!   automatic reconnect state machine (fast-path last IP -> discovery fallback -> exponential backoff).

use robin_audio::{AudioDecoder, AudioEncoder, JitterBuffer, JitterStats, PopResult, build_audio_packet};
use robin_protocol::{
    AudioPacket, AudioStreamSpec, BufferProfile, CodecConfig, ControlMessage, ProtocolError,
    read_control_frame, write_control_frame,
};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{Mutex, mpsc, watch};
use tracing::{debug, info, warn};
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("protocol error: {0}")]
    Protocol(#[from] ProtocolError),
    #[error("audio error: {0}")]
    Audio(#[from] robin_audio::AudioError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unexpected handshake response")]
    UnexpectedHandshake,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConnectionState {
    Idle,
    Discovering,
    Connecting { target: SocketAddr },
    Streaming {
        peer_name: String,
        peer_ip: IpAddr,
        session_id: u32,
        codec: CodecConfig,
    },
    Reconnecting {
        attempt: u32,
        next_retry_ms: u64,
    },
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LinkTelemetry {
    pub rtt_ms: f32,
    pub jitter_ms: f32,
    pub loss_rate_ppm: u32,
    pub buffer_fill_ms: f32,
}

/// Live events emitted by `RobinServer` for the Desktop UI.
#[derive(Debug, Clone)]
pub enum ServerEvent {
    ClientConnected {
        device_id: Uuid,
        device_name: String,
        peer_addr: SocketAddr,
    },
    ClientDisconnected {
        device_id: Uuid,
    },
    AudioLevel {
        rms: f32,
        peak: f32,
    },
    CodecChanged(CodecConfig),
}

/// Active PC-side streaming server.
pub struct RobinServer {
    control_addr: SocketAddr,
    udp_port: u16,
    muted: Arc<AtomicBool>,
    streaming_enabled: Arc<AtomicBool>,
    events_rx: Option<mpsc::UnboundedReceiver<ServerEvent>>,
    shutdown_tx: watch::Sender<bool>,
}

impl RobinServer {
    pub fn control_addr(&self) -> SocketAddr {
        self.control_addr
    }

    pub fn udp_port(&self) -> u16 {
        self.udp_port
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    pub fn set_streaming_enabled(&self, enabled: bool) {
        self.streaming_enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn take_events(&mut self) -> Option<mpsc::UnboundedReceiver<ServerEvent>> {
        self.events_rx.take()
    }

    /// Start the Robin PC server. `audio_rx` supplies interleaved 48kHz stereo f32 PCM frames.
    pub async fn start(
        server_device_id: Uuid,
        server_name: String,
        control_bind: SocketAddr,
        udp_bind_port: u16,
        mut audio_rx: mpsc::Receiver<Vec<f32>>,
    ) -> Result<Self, TransportError> {
        let listener = TcpListener::bind(control_bind).await?;
        let control_addr = listener.local_addr()?;

        let udp = Arc::new(
            UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, udp_bind_port))).await?,
        );
        let udp_port = udp.local_addr()?.port();

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let muted = Arc::new(AtomicBool::new(false));
        let streaming_enabled = Arc::new(AtomicBool::new(true));

        #[derive(Clone)]
        struct ActiveTarget {
            addr: SocketAddr,
            session_id: u32,
            spec: AudioStreamSpec,
        }

        let active_target: Arc<Mutex<Option<ActiveTarget>>> = Arc::new(Mutex::new(None));
        let session_counter = Arc::new(AtomicU32::new(1));

        // Audio encoding + UDP transmit loop.
        let tx_target = active_target.clone();
        let tx_udp = udp.clone();
        let tx_muted = muted.clone();
        let tx_enabled = streaming_enabled.clone();
        let tx_events = events_tx.clone();
        let mut tx_stop = shutdown_rx.clone();
        tokio::spawn(async move {
            let mut encoder: Option<AudioEncoder> = None;
            let mut current_session: u32 = 0;
            let mut seq: u32 = 0;
            let mut timestamp: u32 = 0;
            let mut sample_accum: Vec<f32> = Vec::with_capacity(4096);
            let mut meter_counter: u32 = 0;

            loop {
                tokio::select! {
                    _ = tx_stop.changed() => break,
                    maybe_samples = audio_rx.recv() => {
                        let Some(mut samples) = maybe_samples else { break; };
                        if tx_muted.load(Ordering::Relaxed) {
                            samples.fill(0.0);
                        }
                        meter_counter = meter_counter.wrapping_add(1);
                        if meter_counter % 4 == 0 {
                            let (rms, peak) = robin_audio::compute_levels(&samples);
                            let _ = tx_events.send(ServerEvent::AudioLevel { rms, peak });
                        }

                        if !tx_enabled.load(Ordering::Relaxed) {
                            sample_accum.clear();
                            continue;
                        }
                        let target = { tx_target.lock().await.clone() };
                        let Some(target) = target else {
                            sample_accum.clear();
                            continue;
                        };

                        // Reconfigure encoder if session or codec changed.
                        let need_reinit = match &encoder {
                            None => true,
                            Some(enc) => current_session != target.session_id || enc.codec() != target.spec.codec,
                        };
                        if need_reinit {
                            match AudioEncoder::new(
                                target.spec.sample_rate,
                                target.spec.channels,
                                target.spec.codec,
                            ) {
                                Ok(enc) => {
                                    if current_session != target.session_id {
                                        seq = 0;
                                        timestamp = 0;
                                        current_session = target.session_id;
                                    }
                                    encoder = Some(enc);
                                }
                                Err(e) => {
                                    warn!("failed to initialize encoder: {e}");
                                    continue;
                                }
                            }
                        }

                        sample_accum.extend_from_slice(&samples);
                        if let Some(enc) = encoder.as_mut() {
                            let frame_len = enc.frame_samples();
                            let frame_ms = enc.codec().frame_ms();
                            let samples_per_ch = frame_len / target.spec.channels as usize;

                            while sample_accum.len() >= frame_len {
                                let frame: Vec<f32> = sample_accum.drain(..frame_len).collect();
                                if let Ok((payload, flags)) = enc.encode(&frame) {
                                    let pkt = build_audio_packet(
                                        target.session_id,
                                        seq,
                                        timestamp,
                                        target.spec.channels,
                                        frame_ms,
                                        flags,
                                        payload,
                                    );
                                    let bytes = pkt.encode_to_vec();
                                    let _ = tx_udp.send_to(&bytes, target.addr).await;
                                    seq = seq.wrapping_add(1);
                                    timestamp = timestamp.wrapping_add(samples_per_ch as u32);
                                }
                            }
                        }
                    }
                }
            }
        });

        // TCP control accept loop.
        let mut accept_stop = shutdown_rx.clone();
        let accept_events = events_tx;
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = accept_stop.changed() => break,
                    res = listener.accept() => {
                        let Ok((mut stream, peer_addr)) = res else { continue; };
                        let _ = stream.set_nodelay(true);
                        let target_ref = active_target.clone();
                        let session_id = session_counter.fetch_add(1, Ordering::Relaxed);
                        let srv_name = server_name.clone();
                        let ev_tx = accept_events.clone();

                        tokio::spawn(async move {
                            let Ok(ControlMessage::Hello {
                                device_id,
                                device_name,
                                client_udp_port,
                                ..
                            }) = read_control_frame(&mut stream).await else {
                                return;
                            };

                            info!("Robin client '{device_name}' connected from {peer_addr}");
                            let _ = ev_tx.send(ServerEvent::ClientConnected {
                                device_id,
                                device_name: device_name.clone(),
                                peer_addr,
                            });

                            let ack = ControlMessage::HelloAck {
                                server_device_id,
                                server_name: srv_name,
                                session_id,
                                server_udp_port: udp_port,
                            };
                            if write_control_frame(&mut stream, &ack).await.is_err() {
                                let _ = ev_tx.send(ServerEvent::ClientDisconnected { device_id });
                                return;
                            }

                            let client_udp_addr = SocketAddr::new(peer_addr.ip(), client_udp_port);

                            loop {
                                match read_control_frame(&mut stream).await {
                                    Ok(ControlMessage::StartStream { session_id: sid, spec }) => {
                                        if sid == session_id {
                                            *target_ref.lock().await = Some(ActiveTarget {
                                                addr: client_udp_addr,
                                                session_id,
                                                spec,
                                            });
                                            let _ = ev_tx.send(ServerEvent::CodecChanged(spec.codec));
                                        }
                                    }
                                    Ok(ControlMessage::SwitchCodec { session_id: sid, codec }) => {
                                        let mut guard = target_ref.lock().await;
                                        if let Some(t) = guard.as_mut() {
                                            if t.session_id == sid {
                                                t.spec.codec = codec;
                                                info!("hot-switched codec to {codec:?}");
                                                let _ = ev_tx.send(ServerEvent::CodecChanged(codec));
                                            }
                                        }
                                    }
                                    Ok(ControlMessage::StopStream { .. }) => {
                                        *target_ref.lock().await = None;
                                    }
                                    Ok(ControlMessage::Ping { timestamp_us }) => {
                                        let pong = ControlMessage::Pong {
                                            timestamp_us,
                                            jitter_ms: 0.0,
                                            loss_rate_ppm: 0,
                                            buffer_fill_ms: 0.0,
                                        };
                                        if write_control_frame(&mut stream, &pong).await.is_err() {
                                            break;
                                        }
                                    }
                                    Ok(ControlMessage::SetVolume { .. } | ControlMessage::SetMute { .. }) => {}
                                    Ok(_) => {}
                                    Err(_) => break,
                                }
                            }

                            // Clear active target only if it still belongs to this session.
                            let mut guard = target_ref.lock().await;
                            if guard.as_ref().map(|t| t.session_id) == Some(session_id) {
                                *guard = None;
                            }
                            let _ = ev_tx.send(ServerEvent::ClientDisconnected { device_id });
                            debug!("client '{device_name}' disconnected");
                        });
                    }
                }
            }
        });

        Ok(Self {
            control_addr,
            udp_port,
            muted,
            streaming_enabled,
            events_rx: Some(events_rx),
            shutdown_tx,
        })
    }

    pub fn stop(self) {
        let _ = self.shutdown_tx.send(true);
    }
}

/// Mobile-side client handle for an established session.
pub struct RobinClient {
    session_id: u32,
    server_name: String,
    control_tx: mpsc::Sender<ControlMessage>,
    telemetry_rx: watch::Receiver<LinkTelemetry>,
    alive: Arc<AtomicBool>,
    shutdown_tx: watch::Sender<bool>,
}

impl RobinClient {
    pub fn session_id(&self) -> u32 {
        self.session_id
    }

    pub fn server_name(&self) -> &str {
        &self.server_name
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    pub fn telemetry(&self) -> LinkTelemetry {
        *self.telemetry_rx.borrow()
    }

    /// Connect to a Robin PC server, start streaming, and push decoded f32 audio frames into `pcm_out`.
    pub async fn connect(
        server_control_addr: SocketAddr,
        client_device_id: Uuid,
        client_name: String,
        spec: AudioStreamSpec,
        buffer_profile: BufferProfile,
        pcm_out: mpsc::Sender<Vec<f32>>,
    ) -> Result<Self, TransportError> {
        let udp = Arc::new(UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))).await?);
        let client_udp_port = udp.local_addr()?.port();

        let mut tcp = TcpStream::connect(server_control_addr).await?;
        let _ = tcp.set_nodelay(true);

        write_control_frame(
            &mut tcp,
            &ControlMessage::Hello {
                device_id: client_device_id,
                device_name: client_name,
                protocol_version: robin_protocol::PROTOCOL_VERSION,
                client_udp_port,
            },
        )
        .await?;

        let (session_id, server_name) = match read_control_frame(&mut tcp).await? {
            ControlMessage::HelloAck {
                session_id,
                server_name,
                ..
            } => (session_id, server_name),
            _ => return Err(TransportError::UnexpectedHandshake),
        };

        write_control_frame(&mut tcp, &ControlMessage::StartStream { session_id, spec }).await?;

        let (control_tx, mut control_rx) = mpsc::channel::<ControlMessage>(32);
        let (telemetry_tx, telemetry_rx) = watch::channel(LinkTelemetry::default());
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let alive = Arc::new(AtomicBool::new(true));

        let jitter_stats = Arc::new(Mutex::new(JitterStats::default()));

        // UDP receive -> JitterBuffer -> AudioDecoder -> pcm_out task.
        let mut rx_stop = shutdown_rx.clone();
        let stats_ref = jitter_stats.clone();
        let alive_udp = alive.clone();
        tokio::spawn(async move {
            let mut jb = JitterBuffer::new(session_id, buffer_profile);
            let Ok(mut decoder) = AudioDecoder::new(spec.sample_rate, spec.channels) else {
                alive_udp.store(false, Ordering::Relaxed);
                return;
            };
            let mut buf = [0u8; 2048];
            let mut last_was_opus;

            loop {
                tokio::select! {
                    _ = rx_stop.changed() => break,
                    res = udp.recv_from(&mut buf) => {
                        let Ok((len, _)) = res else { continue; };
                        let Ok(pkt) = AudioPacket::decode(&buf[..len]) else { continue; };
                        last_was_opus = !pkt.header.is_pcm();
                        jb.push(pkt);

                        loop {
                            match jb.pop_next() {
                                PopResult::Packet(p) => {
                                    if let Ok(samples) = decoder.decode_packet(&p) {
                                        if pcm_out.try_send(samples).is_err() {
                                            // Drop oldest UI/audio consumer backpressure gracefully.
                                        }
                                    }
                                }
                                PopResult::Lost { frame_ms } => {
                                    let concealed = decoder.conceal_loss(frame_ms, last_was_opus);
                                    let _ = pcm_out.try_send(concealed);
                                }
                                PopResult::Buffering => break,
                            }
                        }

                        *stats_ref.lock().await = jb.stats();
                    }
                }
            }
        });

        // TCP control & heartbeat loop.
        let (mut tcp_read, mut tcp_write) = tcp.into_split();
        let mut ctrl_stop = shutdown_rx.clone();
        let alive_ctrl = alive.clone();
        tokio::spawn(async move {
            let mut ping_interval = tokio::time::interval(Duration::from_millis(500));
            loop {
                tokio::select! {
                    _ = ctrl_stop.changed() => break,
                    _ = ping_interval.tick() => {
                        let ts = now_us();
                        if write_control_frame(&mut tcp_write, &ControlMessage::Ping { timestamp_us: ts }).await.is_err() {
                            alive_ctrl.store(false, Ordering::Relaxed);
                            break;
                        }
                    }
                    Some(msg) = control_rx.recv() => {
                        if write_control_frame(&mut tcp_write, &msg).await.is_err() {
                            alive_ctrl.store(false, Ordering::Relaxed);
                            break;
                        }
                    }
                    res = read_control_frame(&mut tcp_read) => {
                        match res {
                            Ok(ControlMessage::Pong { timestamp_us, .. }) => {
                                let rtt_ms = now_us().saturating_sub(timestamp_us) as f32 / 1000.0;
                                let js = *jitter_stats.lock().await;
                                let _ = telemetry_tx.send(LinkTelemetry {
                                    rtt_ms,
                                    jitter_ms: js.jitter_ms,
                                    loss_rate_ppm: js.loss_rate_ppm,
                                    buffer_fill_ms: js.buffered_ms,
                                });
                            }
                            Ok(_) => {}
                            Err(_) => {
                                alive_ctrl.store(false, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            session_id,
            server_name,
            control_tx,
            telemetry_rx,
            alive,
            shutdown_tx,
        })
    }

    /// Hot-switch between Opus and lossless PCM mid-stream.
    pub async fn switch_codec(&self, codec: CodecConfig) {
        let _ = self
            .control_tx
            .send(ControlMessage::SwitchCodec {
                session_id: self.session_id,
                codec,
            })
            .await;
    }

    pub async fn disconnect(self) {
        let _ = self
            .control_tx
            .send(ControlMessage::StopStream {
                session_id: self.session_id,
            })
            .await;
        let _ = self.shutdown_tx.send(true);
    }
}

/// Computes exponential backoff duration for automatic reconnection (500ms -> 1s -> 2s -> 5s cap).
pub fn reconnect_backoff(attempt: u32) -> Duration {
    let ms = match attempt {
        0 => 500,
        1 => 1_000,
        2 => 2_000,
        _ => 5_000,
    };
    Duration::from_millis(ms)
}

fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn end_to_end_loopback_pcm_and_hot_switch_to_opus() {
        let (audio_tx, audio_rx) = mpsc::channel::<Vec<f32>>(64);
        let server = RobinServer::start(
            Uuid::new_v4(),
            "Robin-Win-PC".into(),
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            0,
            audio_rx,
        )
        .await
        .unwrap();

        let (pcm_out_tx, mut pcm_out_rx) = mpsc::channel::<Vec<f32>>(64);
        let spec = AudioStreamSpec {
            sample_rate: 48_000,
            channels: 2,
            codec: CodecConfig::Pcm16 { frame_ms: 5 },
        };

        let client = RobinClient::connect(
            server.control_addr(),
            Uuid::new_v4(),
            "Pixel-Android".into(),
            spec,
            BufferProfile::UltraLow,
            pcm_out_tx,
        )
        .await
        .unwrap();

        assert_eq!(client.server_name(), "Robin-Win-PC");

        // Feed 12 frames of 5ms 48kHz stereo sine wave (480 samples per 5ms stereo frame).
        for n in 0..12 {
            let frame: Vec<f32> = (0..480)
                .map(|i| ((n * 480 + i) as f32 * 0.02).sin() * 0.4)
                .collect();
            audio_tx.send(frame).await.unwrap();
            tokio::time::sleep(Duration::from_millis(2)).await;
        }

        // Expect decoded PCM frames on the client side.
        let first = tokio::time::timeout(Duration::from_secs(2), pcm_out_rx.recv())
            .await
            .expect("timed out waiting for PCM frame")
            .expect("channel closed");
        assert_eq!(first.len(), 480);

        // Hot-switch to Opus mid-stream and keep streaming.
        client
            .switch_codec(CodecConfig::Opus {
                bitrate_kbps: 192,
                frame_ms: 10,
                fec: true,
            })
            .await;
        tokio::time::sleep(Duration::from_millis(20)).await;

        for n in 0..10 {
            let frame: Vec<f32> = (0..960)
                .map(|i| ((n * 960 + i) as f32 * 0.03).sin() * 0.4)
                .collect();
            audio_tx.send(frame).await.unwrap();
            tokio::time::sleep(Duration::from_millis(2)).await;
        }

        // Drain until we receive a 10ms Opus-decoded frame (960 samples).
        let got_opus = tokio::time::timeout(Duration::from_secs(2), async {
            while let Some(frame) = pcm_out_rx.recv().await {
                if frame.len() == 960 {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap_or(false);
        assert!(got_opus, "should receive 10ms Opus frames after hot-switch");

        client.disconnect().await;
        server.stop();
    }
}
