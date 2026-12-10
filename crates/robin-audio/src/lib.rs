//! Robin audio engine:
//! - Lossless PCM16 / PCM24 packing (5ms frames @ 48kHz stereo fit inside a single UDP packet).
//! - Opus low-latency encoding/decoding with in-band FEC and PLC (packet loss concealment).
//! - Adaptive Jitter Buffer with sequence reordering, loss stats, and fill-level telemetry.
//! - Real-time RMS/peak meter for driving the Liquid Glass UI animations.

use robin_protocol::{AudioPacket, AudioPacketHeader, BufferProfile, CodecConfig, udp_flags};
use std::collections::BTreeMap;
use std::time::Instant;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("invalid frame length: expected {expected} samples, got {actual}")]
    InvalidFrameLen { expected: usize, actual: usize },
    #[error("invalid PCM payload size: {0} bytes")]
    InvalidPcmPayload(usize),
    #[error("unsupported sample rate or channels: {sample_rate}Hz / {channels}ch")]
    UnsupportedFormat { sample_rate: u32, channels: u8 },
    #[error("Opus codec error: {0}")]
    Opus(String),
    #[error("Opus feature not enabled in this build")]
    OpusUnavailable,
}

/// Number of interleaved f32 samples per frame for a given spec.
pub fn samples_per_frame(sample_rate: u32, channels: u8, frame_ms: u8) -> usize {
    (sample_rate as usize * frame_ms as usize / 1000) * channels as usize
}

/// Unified audio encoder supporting hot-swapping between Opus and lossless PCM16/PCM24.
pub struct AudioEncoder {
    sample_rate: u32,
    channels: u8,
    codec: CodecConfig,
    #[cfg(feature = "opus-codec")]
    opus: Option<audiopus::coder::Encoder>,
}

impl AudioEncoder {
    pub fn new(sample_rate: u32, channels: u8, codec: CodecConfig) -> Result<Self, AudioError> {
        let mut enc = Self {
            sample_rate,
            channels,
            codec,
            #[cfg(feature = "opus-codec")]
            opus: None,
        };
        enc.set_codec(codec)?;
        Ok(enc)
    }

    pub fn codec(&self) -> CodecConfig {
        self.codec
    }

    pub fn frame_samples(&self) -> usize {
        samples_per_frame(self.sample_rate, self.channels, self.codec.frame_ms())
    }

    /// Hot-switch between Opus and lossless PCM without tearing down the session.
    pub fn set_codec(&mut self, codec: CodecConfig) -> Result<(), AudioError> {
        self.codec = codec;
        match codec {
            CodecConfig::Opus {
                bitrate_kbps,
                fec,
                ..
            } => {
                #[cfg(feature = "opus-codec")]
                {
                    let sr = to_opus_sr(self.sample_rate)?;
                    let ch = to_opus_ch(self.channels)?;
                    let mut encoder = audiopus::coder::Encoder::new(
                        sr,
                        ch,
                        audiopus::Application::Audio,
                    )
                    .map_err(|e| AudioError::Opus(e.to_string()))?;
                    encoder
                        .set_bitrate(audiopus::Bitrate::BitsPerSecond(
                            (bitrate_kbps as i32) * 1000,
                        ))
                        .map_err(|e| AudioError::Opus(e.to_string()))?;
                    encoder
                        .set_inband_fec(fec)
                        .map_err(|e| AudioError::Opus(e.to_string()))?;
                    if fec {
                        let _ = encoder.set_packet_loss_perc(5);
                    }
                    self.opus = Some(encoder);
                    Ok(())
                }
                #[cfg(not(feature = "opus-codec"))]
                {
                    let _ = (bitrate_kbps, fec);
                    Err(AudioError::OpusUnavailable)
                }
            }
            CodecConfig::Pcm16 { .. } | CodecConfig::Pcm24 { .. } => {
                #[cfg(feature = "opus-codec")]
                {
                    self.opus = None;
                }
                Ok(())
            }
        }
    }

    /// Encode one frame of interleaved f32 samples (-1.0..=1.0) into UDP payload bytes and header flags.
    pub fn encode(&mut self, pcm_f32: &[f32]) -> Result<(Vec<u8>, u8), AudioError> {
        let expected = self.frame_samples();
        if pcm_f32.len() != expected {
            return Err(AudioError::InvalidFrameLen {
                expected,
                actual: pcm_f32.len(),
            });
        }

        // Silence detection: avoid wasting bandwidth on pure digital silence while still keeping heartbeat.
        let is_silent = pcm_f32.iter().all(|&s| s.abs() < 1e-6);
        if is_silent {
            let base_flag = match self.codec {
                CodecConfig::Opus { .. } => 0,
                CodecConfig::Pcm16 { .. } => udp_flags::CODEC_PCM,
                CodecConfig::Pcm24 { .. } => udp_flags::CODEC_PCM | udp_flags::IS_PCM24,
            };
            return Ok((Vec::new(), base_flag | udp_flags::IS_SILENCE));
        }

        match self.codec {
            CodecConfig::Pcm16 { .. } => {
                let mut out = Vec::with_capacity(pcm_f32.len() * 2);
                for &s in pcm_f32 {
                    let clamped = s.clamp(-1.0, 1.0);
                    let sample = (clamped * i16::MAX as f32).round() as i16;
                    out.extend_from_slice(&sample.to_le_bytes());
                }
                Ok((out, udp_flags::CODEC_PCM))
            }
            CodecConfig::Pcm24 { .. } => {
                let mut out = Vec::with_capacity(pcm_f32.len() * 3);
                const MAX_24: f32 = 8_388_607.0;
                for &s in pcm_f32 {
                    let clamped = s.clamp(-1.0, 1.0);
                    let sample = (clamped * MAX_24).round() as i32;
                    let bytes = sample.to_le_bytes();
                    out.extend_from_slice(&bytes[0..3]);
                }
                Ok((out, udp_flags::CODEC_PCM | udp_flags::IS_PCM24))
            }
            CodecConfig::Opus { fec, .. } => {
                #[cfg(feature = "opus-codec")]
                {
                    let enc = self
                        .opus
                        .as_mut()
                        .ok_or_else(|| AudioError::Opus("encoder not initialized".into()))?;
                    let mut out = vec![0u8; 1400];
                    let len = enc
                        .encode_float(pcm_f32, &mut out)
                        .map_err(|e| AudioError::Opus(e.to_string()))?;
                    out.truncate(len);
                    let flags = if fec { udp_flags::IS_FEC } else { 0 };
                    Ok((out, flags))
                }
                #[cfg(not(feature = "opus-codec"))]
                {
                    let _ = fec;
                    Err(AudioError::OpusUnavailable)
                }
            }
        }
    }
}

/// Unified audio decoder supporting Opus (with PLC) and lossless PCM16/PCM24.
pub struct AudioDecoder {
    sample_rate: u32,
    channels: u8,
    #[cfg(feature = "opus-codec")]
    opus: Option<audiopus::coder::Decoder>,
}

impl AudioDecoder {
    pub fn new(sample_rate: u32, channels: u8) -> Result<Self, AudioError> {
        #[cfg(feature = "opus-codec")]
        let opus = {
            let sr = to_opus_sr(sample_rate)?;
            let ch = to_opus_ch(channels)?;
            Some(
                audiopus::coder::Decoder::new(sr, ch)
                    .map_err(|e| AudioError::Opus(e.to_string()))?,
            )
        };
        Ok(Self {
            sample_rate,
            channels,
            #[cfg(feature = "opus-codec")]
            opus,
        })
    }

    /// Decode a received custom UDP packet into interleaved f32 samples.
    pub fn decode_packet(&mut self, packet: &AudioPacket) -> Result<Vec<f32>, AudioError> {
        let frame_samples =
            samples_per_frame(self.sample_rate, self.channels, packet.header.frame_ms());

        if packet.header.is_silence() {
            return Ok(vec![0.0f32; frame_samples]);
        }

        if packet.header.is_pcm() {
            if packet.header.is_pcm24() {
                if packet.payload.len() % 3 != 0 {
                    return Err(AudioError::InvalidPcmPayload(packet.payload.len()));
                }
                const SCALE: f32 = 1.0 / 8_388_608.0;
                let mut out = Vec::with_capacity(packet.payload.len() / 3);
                for chunk in packet.payload.chunks_exact(3) {
                    // Sign-extend 24-bit little-endian integer into i32.
                    let sign = if chunk[2] & 0x80 != 0 { 0xFF } else { 0x00 };
                    let val = i32::from_le_bytes([chunk[0], chunk[1], chunk[2], sign]);
                    out.push((val as f32) * SCALE);
                }
                Ok(out)
            } else {
                if packet.payload.len() % 2 != 0 {
                    return Err(AudioError::InvalidPcmPayload(packet.payload.len()));
                }
                const SCALE: f32 = 1.0 / 32_768.0;
                let mut out = Vec::with_capacity(packet.payload.len() / 2);
                for chunk in packet.payload.chunks_exact(2) {
                    let val = i16::from_le_bytes([chunk[0], chunk[1]]);
                    out.push((val as f32) * SCALE);
                }
                Ok(out)
            }
        } else {
            #[cfg(feature = "opus-codec")]
            {
                let dec = self
                    .opus
                    .as_mut()
                    .ok_or_else(|| AudioError::Opus("decoder not initialized".into()))?;
                let mut out = vec![0.0f32; frame_samples];
                let pkt = audiopus::packet::Packet::try_from(packet.payload.as_slice())
                    .map_err(|e| AudioError::Opus(e.to_string()))?;
                let signals = audiopus::MutSignals::try_from(out.as_mut_slice())
                    .map_err(|e| AudioError::Opus(e.to_string()))?;
                let decoded_per_ch = dec
                    .decode_float(Some(pkt), signals, false)
                    .map_err(|e| AudioError::Opus(e.to_string()))?;
                out.truncate(decoded_per_ch * self.channels as usize);
                Ok(out)
            }
            #[cfg(not(feature = "opus-codec"))]
            {
                Err(AudioError::OpusUnavailable)
            }
        }
    }

    /// Generate a Packet Loss Concealment (PLC) frame when a UDP packet goes missing.
    pub fn conceal_loss(&mut self, frame_ms: u8, was_opus: bool) -> Vec<f32> {
        let frame_samples = samples_per_frame(self.sample_rate, self.channels, frame_ms);
        if was_opus {
            #[cfg(feature = "opus-codec")]
            if let Some(dec) = self.opus.as_mut() {
                let mut out = vec![0.0f32; frame_samples];
                if let Ok(signals) = audiopus::MutSignals::try_from(out.as_mut_slice()) {
                    if let Ok(n) = dec.decode_float(None, signals, false) {
                        out.truncate(n * self.channels as usize);
                        return out;
                    }
                }
            }
        }
        vec![0.0f32; frame_samples]
    }
}

#[cfg(feature = "opus-codec")]
fn to_opus_sr(sr: u32) -> Result<audiopus::SampleRate, AudioError> {
    match sr {
        48_000 => Ok(audiopus::SampleRate::Hz48000),
        24_000 => Ok(audiopus::SampleRate::Hz24000),
        16_000 => Ok(audiopus::SampleRate::Hz16000),
        _ => Err(AudioError::UnsupportedFormat {
            sample_rate: sr,
            channels: 2,
        }),
    }
}

#[cfg(feature = "opus-codec")]
fn to_opus_ch(ch: u8) -> Result<audiopus::Channels, AudioError> {
    match ch {
        1 => Ok(audiopus::Channels::Mono),
        2 => Ok(audiopus::Channels::Stereo),
        _ => Err(AudioError::UnsupportedFormat {
            sample_rate: 48_000,
            channels: ch,
        }),
    }
}

/// Telemetry snapshot emitted by the jitter buffer for UI and clock-drift feedback.
#[derive(Debug, Clone, Copy, Default)]
pub struct JitterStats {
    pub buffered_frames: usize,
    pub buffered_ms: f32,
    pub jitter_ms: f32,
    pub packets_received: u64,
    pub packets_lost: u64,
    pub loss_rate_ppm: u32,
}

/// Sequence-ordered adaptive jitter buffer for incoming UDP audio packets.
pub struct JitterBuffer {
    session_id: u32,
    profile: BufferProfile,
    queue: BTreeMap<u32, AudioPacket>,
    next_play_seq: Option<u32>,
    primed: bool,
    last_arrival: Option<(Instant, u32)>,
    jitter_ms: f32,
    packets_received: u64,
    packets_lost: u64,
    last_frame_ms: u8,
}

impl JitterBuffer {
    pub fn new(session_id: u32, profile: BufferProfile) -> Self {
        Self {
            session_id,
            profile,
            queue: BTreeMap::new(),
            next_play_seq: None,
            primed: false,
            last_arrival: None,
            jitter_ms: 0.0,
            packets_received: 0,
            packets_lost: 0,
            last_frame_ms: 10,
        }
    }

    pub fn reset(&mut self, session_id: u32, profile: BufferProfile) {
        self.session_id = session_id;
        self.profile = profile;
        self.queue.clear();
        self.next_play_seq = None;
        self.primed = false;
        self.last_arrival = None;
        self.jitter_ms = 0.0;
        self.packets_received = 0;
        self.packets_lost = 0;
    }

    pub fn push(&mut self, packet: AudioPacket) {
        if packet.header.session_id != self.session_id {
            return;
        }
        let now = Instant::now();
        let seq = packet.header.seq;
        let frame_ms = packet.header.frame_ms().max(1);
        self.last_frame_ms = frame_ms;

        // RFC 3550-style interarrival jitter estimate.
        if let Some((prev_time, prev_ts)) = self.last_arrival {
            let arrival_diff_ms = now.duration_since(prev_time).as_secs_f32() * 1000.0;
            let ts_diff_ms = packet.header.timestamp.wrapping_sub(prev_ts) as f32 / 48.0;
            let d = (arrival_diff_ms - ts_diff_ms).abs();
            self.jitter_ms += (d - self.jitter_ms) / 16.0;
        }
        self.last_arrival = Some((now, packet.header.timestamp));
        self.packets_received += 1;

        if let Some(next_seq) = self.next_play_seq {
            // Drop late packets already played.
            if seq < next_seq {
                return;
            }
        } else {
            self.next_play_seq = Some(seq);
        }

        self.queue.insert(seq, packet);

        // Cap buffer depth to prevent runaway latency spikes after Wi-Fi stalls.
        let max_frames = ((self.profile.target_ms() as usize * 3) / frame_ms as usize).max(6);
        while self.queue.len() > max_frames {
            if let Some((oldest_seq, _)) = self.queue.pop_first() {
                self.next_play_seq = Some(oldest_seq.wrapping_add(1));
            }
        }
    }

    /// Pop the next packet in sequence order, or `None` if still priming or if a packet is lost.
    pub fn pop_next(&mut self) -> PopResult {
        let target_frames =
            ((self.profile.target_ms() as usize) / self.last_frame_ms.max(1) as usize).max(2);

        if !self.primed {
            if self.queue.len() < target_frames {
                return PopResult::Buffering;
            }
            self.primed = true;
        }

        let Some(expected) = self.next_play_seq else {
            return PopResult::Buffering;
        };

        if let Some(pkt) = self.queue.remove(&expected) {
            self.next_play_seq = Some(expected.wrapping_add(1));
            PopResult::Packet(pkt)
        } else if self.queue.is_empty() {
            self.primed = false;
            PopResult::Buffering
        } else {
            // Packet `expected` is missing while newer packets exist -> trigger PLC.
            self.packets_lost += 1;
            self.next_play_seq = Some(expected.wrapping_add(1));
            PopResult::Lost {
                frame_ms: self.last_frame_ms,
            }
        }
    }

    pub fn stats(&self) -> JitterStats {
        let total = self.packets_received + self.packets_lost;
        let loss_rate_ppm = if total > 0 {
            ((self.packets_lost as f64 / total as f64) * 1_000_000.0) as u32
        } else {
            0
        };
        JitterStats {
            buffered_frames: self.queue.len(),
            buffered_ms: self.queue.len() as f32 * self.last_frame_ms as f32,
            jitter_ms: self.jitter_ms,
            packets_received: self.packets_received,
            packets_lost: self.packets_lost,
            loss_rate_ppm,
        }
    }
}

#[derive(Debug)]
pub enum PopResult {
    Buffering,
    Packet(AudioPacket),
    Lost { frame_ms: u8 },
}

/// Computes normalized audio RMS and peak (0.0..=1.0) to drive the Liquid Glass visualizer.
pub fn compute_levels(samples: &[f32]) -> (f32, f32) {
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    let mut sum_sq = 0.0f32;
    let mut peak = 0.0f32;
    for &s in samples {
        let a = s.abs();
        sum_sq += a * a;
        if a > peak {
            peak = a;
        }
    }
    let rms = (sum_sq / samples.len() as f32).sqrt().clamp(0.0, 1.0);
    (rms, peak.clamp(0.0, 1.0))
}

/// Helper to wrap encoded payload bytes into a ready-to-send custom UDP `AudioPacket`.
pub fn build_audio_packet(
    session_id: u32,
    seq: u32,
    timestamp: u32,
    channels: u8,
    frame_ms: u8,
    flags: u8,
    payload: Vec<u8>,
) -> AudioPacket {
    AudioPacket {
        header: AudioPacketHeader {
            version: robin_protocol::PROTOCOL_VERSION,
            flags,
            codec_meta: AudioPacketHeader::pack_meta(channels, frame_ms),
            session_id,
            seq,
            timestamp,
            frag_idx: 0,
            frag_total: 1,
            payload_len: payload.len() as u16,
        },
        payload,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_frame(samples: usize) -> Vec<f32> {
        (0..samples)
            .map(|i| (i as f32 * 0.05).sin() * 0.5)
            .collect()
    }

    #[test]
    fn lossless_pcm16_and_pcm24_roundtrip() {
        for codec in [
            CodecConfig::Pcm16 { frame_ms: 5 },
            CodecConfig::Pcm24 { frame_ms: 5 },
        ] {
            let mut enc = AudioEncoder::new(48_000, 2, codec).unwrap();
            let mut dec = AudioDecoder::new(48_000, 2).unwrap();
            let input = sine_frame(enc.frame_samples());

            let (payload, flags) = enc.encode(&input).unwrap();
            let pkt = build_audio_packet(1, 0, 0, 2, 5, flags, payload);
            let output = dec.decode_packet(&pkt).unwrap();

            assert_eq!(output.len(), input.len());
            let max_err = input
                .iter()
                .zip(output.iter())
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(max_err < 1e-3, "max PCM quantization error too high: {max_err}");
        }
    }

    #[cfg(feature = "opus-codec")]
    #[test]
    fn opus_encode_decode_and_plc() {
        let codec = CodecConfig::Opus {
            bitrate_kbps: 192,
            frame_ms: 10,
            fec: true,
        };
        let mut enc = AudioEncoder::new(48_000, 2, codec).unwrap();
        let mut dec = AudioDecoder::new(48_000, 2).unwrap();
        let input = sine_frame(enc.frame_samples());

        let (payload, flags) = enc.encode(&input).unwrap();
        assert!(!payload.is_empty());
        assert!(payload.len() < 600);

        let pkt = build_audio_packet(1, 1, 480, 2, 10, flags, payload);
        let decoded = dec.decode_packet(&pkt).unwrap();
        assert_eq!(decoded.len(), input.len());

        let plc = dec.conceal_loss(10, true);
        assert_eq!(plc.len(), input.len());
    }

    #[test]
    fn jitter_buffer_reorders_and_detects_loss() {
        let mut jb = JitterBuffer::new(9, BufferProfile::UltraLow);
        let make = |seq: u32| build_audio_packet(9, seq, seq * 480, 2, 10, 0, vec![1, 2, 3]);

        // Push out-of-order: 0, 2, 3 (seq 1 missing)
        jb.push(make(0));
        jb.push(make(2));
        jb.push(make(3));

        match jb.pop_next() {
            PopResult::Packet(p) => assert_eq!(p.header.seq, 0),
            other => panic!("expected seq 0, got {other:?}"),
        }
        match jb.pop_next() {
            PopResult::Lost { frame_ms } => assert_eq!(frame_ms, 10),
            other => panic!("expected loss for seq 1, got {other:?}"),
        }
        match jb.pop_next() {
            PopResult::Packet(p) => assert_eq!(p.header.seq, 2),
            other => panic!("expected seq 2, got {other:?}"),
        }
        assert_eq!(jb.stats().packets_lost, 1);
    }
}
