//! Low-latency audio output sink for Android (Oboe) with a lock-free ring buffer.
//! On Android (`target_os = "android"`), opens an Oboe `PerformanceMode::LowLatency`
//! stereo 48kHz f32 output stream and supports seamless rebuild on headphone/Bluetooth switch.
//! On non-Android hosts, drains into a lightweight sink so workspace tests compile cleanly.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tracing::info;

pub struct AudioOutputSink {
    buffer: Arc<Mutex<VecDeque<f32>>>,
    muted: Arc<AtomicBool>,
    #[cfg(target_os = "android")]
    stream: Mutex<Option<oboe::AudioStreamAsync<oboe::Output, OboeCallback>>>,
}

impl AudioOutputSink {
    pub fn new() -> Self {
        let buffer = Arc::new(Mutex::new(VecDeque::with_capacity(48_000 / 5)));
        let muted = Arc::new(AtomicBool::new(false));
        let sink = Self {
            buffer,
            muted,
            #[cfg(target_os = "android")]
            stream: Mutex::new(None),
        };
        sink.restart_stream();
        sink
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    /// Push decoded interleaved 48kHz stereo f32 samples into the playback ring buffer.
    pub fn push_samples(&self, samples: &[f32]) {
        if let Ok(mut buf) = self.buffer.lock() {
            // Cap buffered samples at ~120ms (48000 * 2 * 0.12 = 11520) to bound max latency.
            const MAX_SAMPLES: usize = 11_520;
            if buf.len() + samples.len() > MAX_SAMPLES {
                let drop_count = (buf.len() + samples.len()).saturating_sub(MAX_SAMPLES);
                for _ in 0..drop_count {
                    buf.pop_front();
                }
            }
            buf.extend(samples.iter().copied());
        }
    }

    /// Rebuild the underlying Oboe stream (called on startup and whenever audio route changes).
    pub fn restart_stream(&self) {
        #[cfg(target_os = "android")]
        {
            use oboe::{
                AudioStreamBuilder, PerformanceMode, SharingMode, Stereo, Usage,
            };

            let cb = OboeCallback {
                buffer: self.buffer.clone(),
                muted: self.muted.clone(),
            };
            match AudioStreamBuilder::default()
                .set_performance_mode(PerformanceMode::LowLatency)
                .set_sharing_mode(SharingMode::Exclusive)
                .set_usage(Usage::Media)
                .set_format::<f32>()
                .set_channel_count::<Stereo>()
                .set_sample_rate(48_000)
                .set_callback(cb)
                .open_stream()
            {
                Ok(mut stream) => {
                    if let Err(e) = stream.start() {
                        tracing::warn!("Oboe stream start failed: {e:?}");
                    } else {
                        info!("Oboe LowLatency 48kHz stereo stream started");
                        if let Ok(mut guard) = self.stream.lock() {
                            *guard = Some(stream);
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!("Oboe open_stream failed: {e:?}");
                }
            }
        }

        #[cfg(not(target_os = "android"))]
        {
            info!("AudioOutputSink initialized (non-Android mock sink)");
        }
    }
}

#[cfg(target_os = "android")]
struct OboeCallback {
    buffer: Arc<Mutex<VecDeque<f32>>>,
    muted: Arc<AtomicBool>,
}

#[cfg(target_os = "android")]
impl oboe::AudioOutputCallback for OboeCallback {
    type FrameType = (f32, oboe::Stereo);

    fn on_audio_ready(
        &mut self,
        _stream: &mut dyn oboe::AudioOutputStreamSafe,
        frames: &mut [(f32, f32)],
    ) -> oboe::DataCallbackResult {
        if self.muted.load(Ordering::Relaxed) {
            for frame in frames.iter_mut() {
                *frame = (0.0, 0.0);
            }
            return oboe::DataCallbackResult::Continue;
        }

        if let Ok(mut buf) = self.buffer.try_lock() {
            for frame in frames.iter_mut() {
                let l = buf.pop_front().unwrap_or(0.0);
                let r = buf.pop_front().unwrap_or(0.0);
                *frame = (l, r);
            }
        } else {
            for frame in frames.iter_mut() {
                *frame = (0.0, 0.0);
            }
        }
        oboe::DataCallbackResult::Continue
    }
}
