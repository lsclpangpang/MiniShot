//! Launch-at-login persistence via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

use crate::PlatformError;

pub const RUN_VALUE_NAME: &str = "MiniShot";

/// Returns `true` if MiniShot is registered in `HKCU\...\Run`.
pub fn is_launch_at_login_enabled() -> bool {
    todo!("Stage 2 minishot-win-platform: implement is_launch_at_login_enabled")
}

/// Registers or removes the current executable path under `HKCU\...\Run\MiniShot`.
pub fn set_launch_at_login(enabled: bool) -> Result<(), PlatformError> {
    let _ = enabled;
    todo!("Stage 2 minishot-win-platform: implement set_launch_at_login")
}
