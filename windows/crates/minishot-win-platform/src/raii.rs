//! RAII `Drop` guards for Win32 handles, GDI objects, clipboard locks, registry keys, and COM.
//!
//! Wrapping every OS resource guarantees early `?` returns can never leak GDI objects,
//! HGLOBAL allocations, registry handles, COM apartments, or leave the clipboard locked.

use std::ffi::c_void;
use std::marker::PhantomData;
use std::ptr;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    GetLastError, GlobalFree, ERROR_SUCCESS, HGLOBAL, S_FALSE, S_OK,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, HBITMAP, HDC,
    HFONT, HGDIOBJ,
};
use windows_sys::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, OpenClipboard};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyW, RegOpenKeyExW, HKEY, REG_SAM_FLAGS,
};

use crate::PlatformError;

const HGDI_ERROR: HGDIOBJ = (-1isize) as HGDIOBJ;

/// Returns `PlatformError::Win32` populated with `GetLastError()`.
pub fn last_win32_error(api: &'static str) -> PlatformError {
    // SAFETY: `GetLastError` has no preconditions and reads thread-local error state.
    let code = unsafe { GetLastError() };
    PlatformError::Win32 { api, code }
}

/// Owned desktop screen DC (`GetDC(NULL)` -> `ReleaseDC(NULL, hdc)`).
pub struct ScreenDc(HDC);

impl ScreenDc {
    pub fn desktop() -> Result<Self, PlatformError> {
        // SAFETY: Passing NULL requests the entire virtual screen DC.
        let hdc = unsafe { GetDC(ptr::null_mut()) };
        if hdc.is_null() {
            return Err(last_win32_error("GetDC"));
        }
        Ok(Self(hdc))
    }

    pub const fn raw(&self) -> HDC {
        self.0
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was obtained from `GetDC(NULL)` and has not been released.
            unsafe {
                ReleaseDC(ptr::null_mut(), self.0);
            }
        }
    }
}

/// Owned memory DC (`CreateCompatibleDC` -> `DeleteDC`).
pub struct MemoryDc(HDC);

impl MemoryDc {
    pub fn compatible_with(reference: HDC) -> Result<Self, PlatformError> {
        // SAFETY: `reference` is either a valid HDC or NULL (screen-compatible memory DC).
        let hdc = unsafe { CreateCompatibleDC(reference) };
        if hdc.is_null() {
            return Err(last_win32_error("CreateCompatibleDC"));
        }
        Ok(Self(hdc))
    }

    pub const fn raw(&self) -> HDC {
        self.0
    }
}

impl Drop for MemoryDc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was created by `CreateCompatibleDC` and all selected objects have
            // already been restored before `MemoryDc` drops.
            unsafe {
                DeleteDC(self.0);
            }
        }
    }
}

/// Owned GDI bitmap (`DeleteObject` on drop).
pub struct OwnedBitmap(HBITMAP);

impl OwnedBitmap {
    /// Takes ownership of a newly created non-null `HBITMAP`.
    pub fn from_raw(handle: HBITMAP, api: &'static str) -> Result<Self, PlatformError> {
        if handle.is_null() {
            return Err(last_win32_error(api));
        }
        Ok(Self(handle))
    }

    pub const fn raw(&self) -> HBITMAP {
        self.0
    }
}

impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an owned HBITMAP that is no longer selected into any DC.
            unsafe {
                DeleteObject(self.0);
            }
        }
    }
}

/// Owned GDI font (`DeleteObject` on drop).
pub struct OwnedFont(HFONT);

impl OwnedFont {
    /// Takes ownership of a newly created non-null `HFONT`.
    pub fn from_raw(handle: HFONT, api: &'static str) -> Result<Self, PlatformError> {
        if handle.is_null() {
            return Err(last_win32_error(api));
        }
        Ok(Self(handle))
    }

    pub const fn raw(&self) -> HFONT {
        self.0
    }
}

impl Drop for OwnedFont {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an owned HFONT that is no longer selected into any DC.
            unsafe {
                DeleteObject(self.0);
            }
        }
    }
}

/// Scoped `SelectObject` guard that restores the previous GDI object on `Drop`.
///
/// Lifetime `'a` ties this guard to both the `MemoryDc` and the selected GDI object so Rust's
/// borrow checker guarantees the object is deselected before either the object or DC is deleted.
pub struct SelectedObject<'a> {
    hdc: HDC,
    prev: HGDIOBJ,
    _borrow: PhantomData<&'a ()>,
}

impl<'a> SelectedObject<'a> {
    pub fn select_bitmap(dc: &'a MemoryDc, bmp: &'a OwnedBitmap) -> Result<Self, PlatformError> {
        Self::select_raw(dc.raw(), bmp.raw())
    }

    pub fn select_font(dc: &'a MemoryDc, font: &'a OwnedFont) -> Result<Self, PlatformError> {
        Self::select_raw(dc.raw(), font.raw())
    }

    fn select_raw(hdc: HDC, obj: HGDIOBJ) -> Result<Self, PlatformError> {
        // SAFETY: `hdc` and `obj` are live valid GDI handles for `'a`.
        let prev = unsafe { SelectObject(hdc, obj) };
        if prev.is_null() || prev == HGDI_ERROR {
            return Err(last_win32_error("SelectObject"));
        }
        Ok(Self {
            hdc,
            prev,
            _borrow: PhantomData,
        })
    }
}

impl Drop for SelectedObject<'_> {
    fn drop(&mut self) {
        // SAFETY: Restores the stock/previous GDI object into `self.hdc` before `obj` or `dc` drops.
        unsafe {
            SelectObject(self.hdc, self.prev);
        }
    }
}

/// Owned `GMEM_MOVEABLE` allocation (`GlobalFree` on drop unless ownership is transferred via `disarm`).
pub struct OwnedGlobal(HGLOBAL);

impl OwnedGlobal {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, PlatformError> {
        let alloc_len = bytes.len().max(1);
        // SAFETY: Allocates moveable memory of `alloc_len` bytes.
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, alloc_len) };
        if handle.is_null() {
            return Err(last_win32_error("GlobalAlloc"));
        }
        let owned = Self(handle);
        {
            let mut locked = owned.lock()?;
            if !bytes.is_empty() {
                // SAFETY: `locked.ptr` points to at least `bytes.len()` writable bytes and does
                // not overlap `bytes`.
                unsafe {
                    ptr::copy_nonoverlapping(bytes.as_ptr(), locked.as_mut_ptr(), bytes.len());
                }
            }
        }
        Ok(owned)
    }

    fn lock(&self) -> Result<GlobalLockGuard, PlatformError> {
        // SAFETY: `self.0` is a valid moveable HGLOBAL handle.
        let ptr = unsafe { GlobalLock(self.0) };
        if ptr.is_null() {
            return Err(last_win32_error("GlobalLock"));
        }
        Ok(GlobalLockGuard {
            handle: self.0,
            ptr: ptr.cast::<u8>(),
        })
    }

    pub const fn raw(&self) -> HGLOBAL {
        self.0
    }

    /// Relinquishes ownership (e.g., after `SetClipboardData` succeeds and Windows owns the handle).
    pub fn disarm(mut self) {
        self.0 = ptr::null_mut();
    }
}

impl Drop for OwnedGlobal {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Only called when ownership was NOT transferred to Windows clipboard.
            unsafe {
                GlobalFree(self.0);
            }
        }
    }
}

struct GlobalLockGuard {
    handle: HGLOBAL,
    ptr: *mut u8,
}

impl GlobalLockGuard {
    fn as_mut_ptr(&mut self) -> *mut u8 {
        self.ptr
    }
}

impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        // SAFETY: Matches the successful `GlobalLock` call in `OwnedGlobal::lock`.
        unsafe {
            GlobalUnlock(self.handle);
        }
    }
}

/// Scoped Win32 clipboard lock (`OpenClipboard` with bounded retry -> `CloseClipboard` on drop).
pub struct ClipboardGuard;

impl ClipboardGuard {
    const MAX_ATTEMPTS: usize = 10;
    const RETRY_DELAY: Duration = Duration::from_millis(10);

    pub fn open() -> Result<Self, PlatformError> {
        for attempt in 0..Self::MAX_ATTEMPTS {
            // SAFETY: Passing NULL associates the open clipboard with the current task.
            if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
                return Ok(Self);
            }
            if attempt + 1 < Self::MAX_ATTEMPTS {
                std::thread::sleep(Self::RETRY_DELAY);
            }
        }
        Err(last_win32_error("OpenClipboard"))
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: Always balances the successful `OpenClipboard` call.
        unsafe {
            CloseClipboard();
        }
    }
}

/// Owned Windows Registry key handle (`RegCloseKey` on drop).
pub struct RegKeyGuard(HKEY);

impl RegKeyGuard {
    pub fn open(root: HKEY, subkey_w: &[u16], access: REG_SAM_FLAGS) -> Result<Self, u32> {
        let mut hkey: HKEY = ptr::null_mut();
        // SAFETY: `subkey_w` is NUL-terminated UTF-16 and `hkey` receives the opened handle.
        let status = unsafe { RegOpenKeyExW(root, subkey_w.as_ptr(), 0, access, &mut hkey) };
        if status != ERROR_SUCCESS {
            return Err(status);
        }
        Ok(Self(hkey))
    }

    pub fn create_or_open(
        root: HKEY,
        subkey_w: &[u16],
        access: REG_SAM_FLAGS,
    ) -> Result<Self, u32> {
        if let Ok(key) = Self::open(root, subkey_w, access) {
            return Ok(key);
        }
        let mut hkey: HKEY = ptr::null_mut();
        // SAFETY: `subkey_w` is NUL-terminated UTF-16 and `hkey` receives the created/opened handle.
        let status = unsafe { RegCreateKeyW(root, subkey_w.as_ptr(), &mut hkey) };
        if status != ERROR_SUCCESS {
            return Err(status);
        }
        Ok(Self(hkey))
    }

    pub const fn raw(&self) -> HKEY {
        self.0
    }
}

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an open registry key handle owned exclusively by this guard.
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
}

/// Scoped STA COM initializer (`CoInitializeEx` -> `CoUninitialize` only when `S_OK` or `S_FALSE`).
pub struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    pub fn init_sta() -> Self {
        // SAFETY: Standard STA initialization on the calling UI thread.
        let hr = unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        Self {
            should_uninit: hr == S_OK || hr == S_FALSE,
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Balances `CoInitializeEx` only when it returned `S_OK` or `S_FALSE`
            // (never when `RPC_E_CHANGED_MODE` was returned).
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// Owned COM task allocator pointer (`CoTaskMemFree` on drop, e.g. shell PIDLs).
pub struct CoTaskMemGuard<T>(*mut T);

impl<T> CoTaskMemGuard<T> {
    pub fn new(ptr: *mut T) -> Option<Self> {
        if ptr.is_null() {
            None
        } else {
            Some(Self(ptr))
        }
    }

    pub const fn as_ptr(&self) -> *const T {
        self.0
    }
}

impl<T> Drop for CoTaskMemGuard<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was allocated by the COM task allocator (e.g. `SHBrowseForFolderW`).
            unsafe {
                CoTaskMemFree(self.0.cast::<c_void>());
            }
        }
    }
}
