# Robin

Low-latency PC-to-Android audio streaming built with **Rust + Rune** (`anomalyco/rune`) on both ends, featuring a standalone **Liquid Glass** UI crate.

## Architecture

- **Protocol (`crates/robin-protocol`)**: TCP control channel (`postcard` framing) + 20-byte custom UDP audio packets (`MAGIC = 0xA55A`), MTU-safe for both Opus (10ms) and lossless PCM16/24 (5ms @ 48kHz stereo).
- **Audio Engine (`crates/robin-audio`)**: Opus (with in-band FEC & PLC) + lossless PCM16/PCM24 hot-switching, adaptive Jitter Buffer, and real-time audio level metering.
- **Discovery (`crates/robin-discovery`)**: Dual-channel LAN discovery via mDNS (`_robin-audio._tcp.local.`) + UDP broadcast probe fallback.
- **Transport (`crates/robin-transport`)**: PC streaming server + Android client with fast-path reconnect, discovery fallback, and exponential backoff.
- **Persistence (`crates/robin-state`)**: Atomic JSON config storing persistent `device_id`, codec preferences, and restart auto-resume state.
- **UI (`crates/robin-ui`)**: Standalone Liquid Glass Rune UI crate shared across Windows Desktop and Android Mobile.
- **Windows (`crates/robin-capture-win`, `apps/desktop-win`)**: WASAPI Loopback capture with silence keepalive + Rune desktop app.
- **Android (`apps/mobile-android`)**: Rust `cdylib` receiver + thin Kotlin `ForegroundService` (`mediaPlayback`, `WIFI_MODE_FULL_LOW_LATENCY`, `PARTIAL_WAKE_LOCK`, `NetworkCallback`).

## Quick Start

```bash
# Run all core & headless Rune UI tests
cargo test --workspace

# Run desktop app (supports headless snapshot via Rune)
cargo run -p robin-desktop-win
```
