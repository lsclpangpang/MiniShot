//! Named Win32 mutex ensuring only one MiniShot tray instance runs per user session.

use windows_sys::Win32::Foundation::HANDLE;

use crate::PlatformError;

pub const DEFAULT_MUTEX_NAME: &str = "Local\\MiniShotSingleInstanceMutex";

pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    /// Acquires the named mutex. Returns `Ok(None)` if another instance already holds it.
    pub fn acquire(name: &str) -> Result<Option<Self>, PlatformError> {
        let _ = name;
        todo!("Stage 2 minishot-win-platform: implement SingleInstanceGuard::acquire")
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        let _ = self.handle;
        // Stage 2 minishot-win-platform: call CloseHandle(self.handle)
    }
}
