//! Windows WASAPI Loopback audio capture for Robin.
//! On Windows, captures system audio in event-driven loopback mode with:
//! - Automatic silence-keepalive frames when Windows pauses loopback delivery
//! - Automatic default-playback-device change detection (headphone plug/unplug) with seamless re-acquisition
//! On non-Windows hosts, provides a synthetic test-tone source so workspace tests run everywhere.

use thiserror::Error;
use tokio::sync::{mpsc, watch};

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("WASAPI capture error: {0}")]
    Backend(String),
}

#[derive(Debug, Clone, Copy)]
pub struct CaptureConfig {
    pub sample_rate: u32,
    pub channels: u8,
    pub chunk_ms: u8,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            channels: 2,
            chunk_ms: 5,
        }
    }
}

/// Lifecycle notifications from the capture backend.
#[derive(Debug, Clone)]
pub enum CaptureEvent {
    DeviceActive { name: String },
    DeviceReacquiring { reason: String },
}

pub struct CaptureHandle {
    shutdown_tx: watch::Sender<bool>,
}

impl CaptureHandle {
    pub fn stop(self) {
        let _ = self.shutdown_tx.send(true);
    }
}

/// Start capturing system audio and pushing interleaved f32 chunks into `out_tx`.
pub fn start_system_loopback(
    config: CaptureConfig,
    out_tx: mpsc::Sender<Vec<f32>>,
    event_tx: Option<mpsc::UnboundedSender<CaptureEvent>>,
) -> Result<CaptureHandle, CaptureError> {
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    #[cfg(windows)]
    {
        spawn_wasapi_loopback(config, out_tx, event_tx, shutdown_rx)?;
    }

    #[cfg(not(windows))]
    {
        spawn_synthetic_capture(config, out_tx, event_tx, shutdown_rx);
    }

    Ok(CaptureHandle { shutdown_tx })
}

#[cfg(windows)]
fn spawn_wasapi_loopback(
    config: CaptureConfig,
    out_tx: mpsc::Sender<Vec<f32>>,
    event_tx: Option<mpsc::UnboundedSender<CaptureEvent>>,
    shutdown_rx: watch::Receiver<bool>,
) -> Result<(), CaptureError> {
    std::thread::Builder::new()
        .name("robin-wasapi-loopback".into())
        .spawn(move || {
            let _ = wasapi::initialize_mta();
            loop {
                if *shutdown_rx.borrow() {
                    break;
                }
                if let Err(err) = run_wasapi_session(config, &out_tx, event_tx.as_ref(), &shutdown_rx) {
                    tracing::warn!("WASAPI loopback interrupted (re-acquiring default device): {err}");
                    if let Some(tx) = &event_tx {
                        let _ = tx.send(CaptureEvent::DeviceReacquiring { reason: err });
                    }
                    std::thread::sleep(std::time::Duration::from_millis(120));
                }
            }
        })
        .map_err(|e| CaptureError::Backend(e.to_string()))?;
    Ok(())
}

#[cfg(windows)]
fn run_wasapi_session(
    config: CaptureConfig,
    out_tx: &mpsc::Sender<Vec<f32>>,
    event_tx: Option<&mpsc::UnboundedSender<CaptureEvent>>,
    shutdown_rx: &watch::Receiver<bool>,
) -> Result<(), String> {
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};
    use wasapi::{Direction, SampleType, ShareMode, WaveFormat, get_default_device};

    let device = get_default_device(&Direction::Render).map_err(|e| e.to_string())?;
    let active_device_id = device.get_id().unwrap_or_default();
    let active_device_name = device
        .get_friendlyname()
        .unwrap_or_else(|_| "Default Audio Output".to_string());

    tracing::info!("WASAPI loopback attached to '{active_device_name}'");
    if let Some(tx) = event_tx {
        let _ = tx.send(CaptureEvent::DeviceActive {
            name: active_device_name,
        });
    }

    let mut audio_client = device.get_iaudioclient().map_err(|e| e.to_string())?;
    let desired = WaveFormat::new(
        32,
        32,
        &SampleType::Float,
        config.sample_rate as usize,
        config.channels as usize,
        None,
    );

    let (def_time, _min_time) = audio_client.get_periods().map_err(|e| e.to_string())?;
    audio_client
        .initialize_client(
            &desired,
            def_time,
            &Direction::Capture,
            &ShareMode::Shared,
            true,
        )
        .map_err(|e| e.to_string())?;

    let h_event = audio_client.set_get_eventhandle().map_err(|e| e.to_string())?;
    let capture_client = audio_client
        .get_audiocaptureclient()
        .map_err(|e| e.to_string())?;
    audio_client.start_stream().map_err(|e| e.to_string())?;

    let block_align = desired.get_blockalign() as usize;
    let mut byte_queue: VecDeque<u8> = VecDeque::with_capacity(block_align * 1024);
    let silence_samples =
        (config.sample_rate as usize * config.chunk_ms as usize / 1000) * config.channels as usize;
    let mut last_endpoint_check = Instant::now();

    while !*shutdown_rx.borrow() {
        // Periodically verify if Windows default render endpoint changed (e.g. headphones plugged in).
        if last_endpoint_check.elapsed() >= Duration::from_millis(500) {
            last_endpoint_check = Instant::now();
            if let Ok(current) = get_default_device(&Direction::Render) {
                if let Ok(curr_id) = current.get_id() {
                    if !active_device_id.is_empty() && curr_id != active_device_id {
                        let _ = audio_client.stop_stream();
                        return Err("default playback device changed".to_string());
                    }
                }
            }
        }

        // Timeout at 20ms so we emit a silence keepalive when Windows pauses loopback callbacks.
        if h_event.wait_for_event(20).is_err() {
            let _ = out_tx.try_send(vec![0.0f32; silence_samples]);
            continue;
        }
        capture_client
            .read_from_device_to_deque(&mut byte_queue)
            .map_err(|e| e.to_string())?;

        if byte_queue.len() >= 4 {
            let usable = (byte_queue.len() / 4) * 4;
            let mut floats = Vec::with_capacity(usable / 4);
            for _ in 0..(usable / 4) {
                let b0 = byte_queue.pop_front().unwrap_or(0);
                let b1 = byte_queue.pop_front().unwrap_or(0);
                let b2 = byte_queue.pop_front().unwrap_or(0);
                let b3 = byte_queue.pop_front().unwrap_or(0);
                floats.push(f32::from_le_bytes([b0, b1, b2, b3]));
            }
            let _ = out_tx.try_send(floats);
        }
    }

    let _ = audio_client.stop_stream();
    Ok(())
}

#[cfg(not(windows))]
fn spawn_synthetic_capture(
    config: CaptureConfig,
    out_tx: mpsc::Sender<Vec<f32>>,
    event_tx: Option<mpsc::UnboundedSender<CaptureEvent>>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    tracing::info!("Starting synthetic loopback source (non-Windows host)");
    if let Some(tx) = event_tx {
        let _ = tx.send(CaptureEvent::DeviceActive {
            name: "Virtual Studio Output".to_string(),
        });
    }
    tokio::spawn(async move {
        let frames_per_chunk = config.sample_rate as usize * config.chunk_ms as usize / 1000;
        let mut phase = 0.0f32;
        let mut ticker =
            tokio::time::interval(std::time::Duration::from_millis(config.chunk_ms as u64));
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => break,
                _ = ticker.tick() => {
                    let mut buf = Vec::with_capacity(frames_per_chunk * config.channels as usize);
                    for _ in 0..frames_per_chunk {
                        let s = (phase * std::f32::consts::TAU).sin() * 0.15;
                        phase = (phase + 440.0 / config.sample_rate as f32) % 1.0;
                        for _ in 0..config.channels {
                            buf.push(s);
                        }
                    }
                    let _ = out_tx.try_send(buf);
                }
            }
        }
    });
}
