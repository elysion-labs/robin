//! Persistent configuration and session-recovery store for Robin.
//! Enables automatic reconnect and restart recovery without relying on static LAN IPs.

use robin_protocol::{BufferProfile, CodecConfig, DEFAULT_CONTROL_PORT};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum StateError {
    #[error("failed to resolve config directory")]
    NoConfigDir,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LastPeer {
    pub device_id: Uuid,
    pub device_name: String,
    pub last_ip: IpAddr,
    pub control_port: u16,
    /// True if the app was actively streaming before exit/restart.
    pub was_streaming: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RobinConfig {
    pub device_id: Uuid,
    pub device_name: String,
    pub control_port: u16,
    pub codec: CodecConfig,
    pub buffer_profile: BufferProfile,
    pub volume: f32,
    pub muted: bool,
    pub auto_reconnect: bool,
    pub auto_resume_on_restart: bool,
    pub launch_on_startup: bool,
    pub last_peer: Option<LastPeer>,
}

impl Default for RobinConfig {
    fn default() -> Self {
        Self {
            device_id: Uuid::new_v4(),
            device_name: default_device_name(),
            control_port: DEFAULT_CONTROL_PORT,
            codec: CodecConfig::default(),
            buffer_profile: BufferProfile::Balanced,
            volume: 1.0,
            muted: false,
            auto_reconnect: true,
            auto_resume_on_restart: true,
            launch_on_startup: true,
            last_peer: None,
        }
    }
}

fn default_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "Robin Device".to_string())
}

pub struct StateStore {
    path: PathBuf,
}

impl StateStore {
    pub fn open_default() -> Result<Self, StateError> {
        let proj = directories::ProjectDirs::from("dev", "robin", "Robin")
            .ok_or(StateError::NoConfigDir)?;
        Ok(Self::at_path(proj.config_dir().join("config.json")))
    }

    pub fn at_path(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Load config from disk; if missing, creates and persists a default config with a fresh UUID.
    pub fn load_or_create(&self) -> Result<RobinConfig, StateError> {
        if self.path.exists() {
            let raw = std::fs::read_to_string(&self.path)?;
            let cfg: RobinConfig = serde_json::from_str(&raw)?;
            Ok(cfg)
        } else {
            let cfg = RobinConfig::default();
            self.save(&cfg)?;
            Ok(cfg)
        }
    }

    /// Atomically persist configuration to disk (write tmp + rename).
    pub fn save(&self, config: &RobinConfig) -> Result<(), StateError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let serialized = serde_json::to_string_pretty(config)?;
        std::fs::write(&tmp, serialized)?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn config_persists_and_recovers_last_peer() {
        let dir = std::env::temp_dir().join(format!("robin-state-test-{}", Uuid::new_v4()));
        let store = StateStore::at_path(dir.join("config.json"));

        let mut cfg = store.load_or_create().unwrap();
        let original_id = cfg.device_id;
        cfg.codec = CodecConfig::Pcm16 { frame_ms: 5 };
        cfg.last_peer = Some(LastPeer {
            device_id: Uuid::new_v4(),
            device_name: "DESKTOP-STUDIO".into(),
            last_ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)),
            control_port: DEFAULT_CONTROL_PORT,
            was_streaming: true,
        });
        store.save(&cfg).unwrap();

        let reloaded = store.load_or_create().unwrap();
        assert_eq!(reloaded.device_id, original_id);
        assert_eq!(reloaded.codec, CodecConfig::Pcm16 { frame_ms: 5 });
        assert!(reloaded.last_peer.unwrap().was_streaming);

        let _ = std::fs::remove_dir_all(dir);
    }
}
