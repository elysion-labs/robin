//! Windows desktop integration helpers:
//! - Registry-based Launch on Startup (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`)
//! - Safe no-op fallbacks on non-Windows hosts so workspace builds/tests succeed anywhere.

use tracing::info;
#[cfg(windows)]
use tracing::warn;

#[cfg(windows)]
const RUN_REG_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_VALUE_NAME: &str = "RobinAudio";

/// Enable or disable Windows Launch on Startup for the current executable.
pub fn set_launch_on_startup(enabled: bool) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        if enabled {
            let Ok(exe) = std::env::current_exe() else {
                warn!("failed to resolve current_exe for startup registration");
                return;
            };
            let exe_quoted = format!("\"{}\" --minimized", exe.display());
            let status = Command::new("reg")
                .args([
                    "add",
                    RUN_REG_KEY,
                    "/v",
                    RUN_VALUE_NAME,
                    "/t",
                    "REG_SZ",
                    "/d",
                    &exe_quoted,
                    "/f",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
            match status {
                Ok(s) if s.success() => info!("Enabled Windows launch-on-startup"),
                Ok(s) => warn!("reg add exited with {s}"),
                Err(e) => warn!("failed to invoke reg add: {e}"),
            }
        } else {
            let status = Command::new("reg")
                .args(["delete", RUN_REG_KEY, "/v", RUN_VALUE_NAME, "/f"])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
            match status {
                Ok(_) => info!("Disabled Windows launch-on-startup"),
                Err(e) => warn!("failed to invoke reg delete: {e}"),
            }
        }
    }

    #[cfg(not(windows))]
    {
        info!("set_launch_on_startup({enabled}) is a Windows-only registry operation (no-op here)");
    }
}
