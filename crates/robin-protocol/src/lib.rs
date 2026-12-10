//! Robin wire protocol:
//! - TCP control plane: length-prefixed `postcard` frames for handshake, codec hot-switch,
//!   volume/mute, heartbeat, and telemetry.
//! - Custom UDP audio plane: fixed 20-byte big-endian header designed to avoid IP fragmentation
//!   for both Opus (10ms) and lossless PCM (5ms @ 48kHz stereo).

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use uuid::Uuid;

pub const PROTOCOL_VERSION: u8 = 1;
pub const UDP_MAGIC: u16 = 0xA55A;
pub const UDP_HEADER_LEN: usize = 20;
/// Safe UDP payload ceiling under standard 1500-byte Ethernet/Wi-Fi MTU.
pub const MAX_SAFE_UDP_PACKET: usize = 1472;
pub const MAX_CONTROL_FRAME_LEN: usize = 64 * 1024;

pub const DEFAULT_CONTROL_PORT: u16 = 48120;
pub const DEFAULT_UDP_PORT: u16 = 48121;
pub const DEFAULT_DISCOVERY_UDP_PORT: u16 = 48123;

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("packet too short: expected at least {expected} bytes, got {actual}")]
    PacketTooShort { expected: usize, actual: usize },
    #[error("invalid UDP magic: 0x{0:04X}")]
    InvalidMagic(u16),
    #[error("unsupported protocol version: {0}")]
    UnsupportedVersion(u8),
    #[error("payload length mismatch: header={header}, actual={actual}")]
    PayloadLengthMismatch { header: usize, actual: usize },
    #[error("control frame too large: {0} bytes")]
    FrameTooLarge(usize),
    #[error("serialization error: {0}")]
    Codec(#[from] postcard::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Supported audio transport codecs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodecConfig {
    /// Low-latency lossy compression with optional in-band FEC.
    Opus {
        bitrate_kbps: u16,
        /// 5, 10, or 20 ms (10 ms recommended for Wi-Fi).
        frame_ms: u8,
        fec: bool,
    },
    /// Lossless 16-bit signed PCM (5ms @ 48kHz stereo = 960 bytes, fits single UDP packet).
    Pcm16 { frame_ms: u8 },
    /// Lossless 24-bit packed PCM (5ms @ 48kHz stereo = 1440 bytes, fits single UDP packet).
    Pcm24 { frame_ms: u8 },
}

impl Default for CodecConfig {
    fn default() -> Self {
        Self::Opus {
            bitrate_kbps: 192,
            frame_ms: 10,
            fec: true,
        }
    }
}

impl CodecConfig {
    pub fn is_lossless(&self) -> bool {
        matches!(self, Self::Pcm16 { .. } | Self::Pcm24 { .. })
    }

    pub fn frame_ms(&self) -> u8 {
        match *self {
            Self::Opus { frame_ms, .. }
            | Self::Pcm16 { frame_ms }
            | Self::Pcm24 { frame_ms } => frame_ms,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Opus { .. } => "Opus",
            Self::Pcm16 { .. } => "PCM 16-bit",
            Self::Pcm24 { .. } => "PCM 24-bit",
        }
    }
}

/// Target jitter-buffer tuning profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BufferProfile {
    /// ~15-25ms target for gaming / video sync.
    UltraLow,
    /// ~30-50ms balanced for daily listening.
    #[default]
    Balanced,
    /// ~60-100ms for congested Wi-Fi.
    Stable,
}

impl BufferProfile {
    pub fn target_ms(&self) -> u16 {
        match self {
            Self::UltraLow => 20,
            Self::Balanced => 35,
            Self::Stable => 70,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioStreamSpec {
    pub sample_rate: u32,
    pub channels: u8,
    pub codec: CodecConfig,
}

impl Default for AudioStreamSpec {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            channels: 2,
            codec: CodecConfig::default(),
        }
    }
}

/// Control messages exchanged over the reliable TCP control channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ControlMessage {
    Hello {
        device_id: Uuid,
        device_name: String,
        protocol_version: u8,
        client_udp_port: u16,
    },
    HelloAck {
        server_device_id: Uuid,
        server_name: String,
        session_id: u32,
        server_udp_port: u16,
    },
    StartStream {
        session_id: u32,
        spec: AudioStreamSpec,
    },
    SwitchCodec {
        session_id: u32,
        codec: CodecConfig,
    },
    StopStream {
        session_id: u32,
    },
    SetVolume {
        volume: f32,
    },
    SetMute {
        muted: bool,
    },
    Ping {
        timestamp_us: u64,
    },
    Pong {
        timestamp_us: u64,
        jitter_ms: f32,
        loss_rate_ppm: u32,
        buffer_fill_ms: f32,
    },
    Error {
        message: String,
    },
}

/// Write a length-prefixed postcard control message to an async TCP stream.
pub async fn write_control_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    msg: &ControlMessage,
) -> Result<(), ProtocolError> {
    let payload = postcard::to_allocvec(msg)?;
    if payload.len() > MAX_CONTROL_FRAME_LEN {
        return Err(ProtocolError::FrameTooLarge(payload.len()));
    }
    let len = payload.len() as u32;
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(&payload).await?;
    writer.flush().await?;
    Ok(())
}

/// Read a length-prefixed postcard control message from an async TCP stream.
pub async fn read_control_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<ControlMessage, ProtocolError> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_CONTROL_FRAME_LEN {
        return Err(ProtocolError::FrameTooLarge(len));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    Ok(postcard::from_bytes(&buf)?)
}

/// Bitflags packed into the low 4 bits of `version_flags`.
pub mod udp_flags {
    pub const CODEC_PCM: u8 = 0b0001;
    pub const IS_FEC: u8 = 0b0010;
    pub const IS_SILENCE: u8 = 0b0100;
    pub const IS_PCM24: u8 = 0b1000;
}

/// Fixed 20-byte big-endian header for custom Robin UDP audio packets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioPacketHeader {
    pub version: u8,
    pub flags: u8,
    /// High 4 bits: channels (1 or 2), low 4 bits: frame_ms (5, 10, 20).
    pub codec_meta: u8,
    pub session_id: u32,
    pub seq: u32,
    /// Cumulative sample counter (at 48kHz, 1ms = 48 samples).
    pub timestamp: u32,
    pub frag_idx: u8,
    pub frag_total: u8,
    pub payload_len: u16,
}

impl AudioPacketHeader {
    pub fn pack_meta(channels: u8, frame_ms: u8) -> u8 {
        ((channels & 0x0F) << 4) | (frame_ms & 0x0F)
    }

    pub fn channels(&self) -> u8 {
        (self.codec_meta >> 4) & 0x0F
    }

    pub fn frame_ms(&self) -> u8 {
        self.codec_meta & 0x0F
    }

    pub fn is_pcm(&self) -> bool {
        (self.flags & udp_flags::CODEC_PCM) != 0
    }

    pub fn is_pcm24(&self) -> bool {
        (self.flags & udp_flags::IS_PCM24) != 0
    }

    pub fn is_silence(&self) -> bool {
        (self.flags & udp_flags::IS_SILENCE) != 0
    }

    pub fn encode(&self, out: &mut [u8; UDP_HEADER_LEN]) {
        out[0..2].copy_from_slice(&UDP_MAGIC.to_be_bytes());
        out[2] = ((self.version & 0x0F) << 4) | (self.flags & 0x0F);
        out[3] = self.codec_meta;
        out[4..8].copy_from_slice(&self.session_id.to_be_bytes());
        out[8..12].copy_from_slice(&self.seq.to_be_bytes());
        out[12..16].copy_from_slice(&self.timestamp.to_be_bytes());
        out[16] = self.frag_idx;
        out[17] = self.frag_total;
        out[18..20].copy_from_slice(&self.payload_len.to_be_bytes());
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() < UDP_HEADER_LEN {
            return Err(ProtocolError::PacketTooShort {
                expected: UDP_HEADER_LEN,
                actual: bytes.len(),
            });
        }
        let magic = u16::from_be_bytes([bytes[0], bytes[1]]);
        if magic != UDP_MAGIC {
            return Err(ProtocolError::InvalidMagic(magic));
        }
        let version = (bytes[2] >> 4) & 0x0F;
        if version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(version));
        }
        let flags = bytes[2] & 0x0F;
        let codec_meta = bytes[3];
        let session_id = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let seq = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let timestamp = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        let frag_idx = bytes[16];
        let frag_total = bytes[17];
        let payload_len = u16::from_be_bytes([bytes[18], bytes[19]]);

        Ok(Self {
            version,
            flags,
            codec_meta,
            session_id,
            seq,
            timestamp,
            frag_idx,
            frag_total,
            payload_len,
        })
    }
}

/// Complete custom UDP audio packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioPacket {
    pub header: AudioPacketHeader,
    pub payload: Vec<u8>,
}

impl AudioPacket {
    pub fn encode_to_vec(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(UDP_HEADER_LEN + self.payload.len());
        let mut hdr_bytes = [0u8; UDP_HEADER_LEN];
        let mut hdr = self.header;
        hdr.payload_len = self.payload.len() as u16;
        hdr.encode(&mut hdr_bytes);
        out.extend_from_slice(&hdr_bytes);
        out.extend_from_slice(&self.payload);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let header = AudioPacketHeader::decode(bytes)?;
        let expected_total = UDP_HEADER_LEN + header.payload_len as usize;
        if bytes.len() != expected_total {
            return Err(ProtocolError::PayloadLengthMismatch {
                header: header.payload_len as usize,
                actual: bytes.len().saturating_sub(UDP_HEADER_LEN),
            });
        }
        Ok(Self {
            header,
            payload: bytes[UDP_HEADER_LEN..].to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn udp_packet_roundtrip_and_mtu_safety() {
        // 5ms of 48kHz stereo 16-bit PCM = 240 frames * 2 ch * 2 bytes = 960 bytes.
        let pcm_5ms = vec![0x42u8; 960];
        let packet = AudioPacket {
            header: AudioPacketHeader {
                version: PROTOCOL_VERSION,
                flags: udp_flags::CODEC_PCM,
                codec_meta: AudioPacketHeader::pack_meta(2, 5),
                session_id: 7,
                seq: 1024,
                timestamp: 48_000,
                frag_idx: 0,
                frag_total: 1,
                payload_len: pcm_5ms.len() as u16,
            },
            payload: pcm_5ms,
        };

        let encoded = packet.encode_to_vec();
        assert!(encoded.len() <= MAX_SAFE_UDP_PACKET);
        assert_eq!(encoded.len(), UDP_HEADER_LEN + 960);

        let decoded = AudioPacket::decode(&encoded).unwrap();
        assert_eq!(decoded, packet);
        assert!(decoded.header.is_pcm());
        assert_eq!(decoded.header.channels(), 2);
        assert_eq!(decoded.header.frame_ms(), 5);
    }

    #[tokio::test]
    async fn control_frame_roundtrip() {
        let msg = ControlMessage::StartStream {
            session_id: 42,
            spec: AudioStreamSpec {
                sample_rate: 48_000,
                channels: 2,
                codec: CodecConfig::Pcm16 { frame_ms: 5 },
            },
        };
        let mut buf = Vec::new();
        write_control_frame(&mut buf, &msg).await.unwrap();

        let mut cursor = std::io::Cursor::new(buf);
        let decoded = read_control_frame(&mut cursor).await.unwrap();
        assert_eq!(decoded, msg);
    }
}
