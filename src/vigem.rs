//! Minimal hand-written FFI to `ViGEmClient.dll` (the ViGEmBus user-mode client).
//!
//! The DLL is loaded dynamically at runtime instead of linking a wrapper crate:
//! if the driver is not installed the app still starts and simply reports the
//! problem in the UI, and we avoid a whole dependency tree (and its version
//! churn) for what is six exported functions. The library handle is
//! intentionally never freed — the process loads it at most a handful of times.
//!
//! API reference: <https://github.com/nefarius/ViGEmBus> (`Client.h`).

use std::ffi::{c_void, CString};
use std::os::windows::ffi::OsStrExt;

// XInput button bits (XUSB_GAMEPAD_*).
pub const BTN_DPAD_UP: u16 = 0x0001;
pub const BTN_DPAD_DOWN: u16 = 0x0002;
pub const BTN_DPAD_LEFT: u16 = 0x0004;
pub const BTN_DPAD_RIGHT: u16 = 0x0008;
pub const BTN_START: u16 = 0x0010;
pub const BTN_BACK: u16 = 0x0020;
pub const BTN_LEFT_THUMB: u16 = 0x0040;
pub const BTN_RIGHT_THUMB: u16 = 0x0080;
pub const BTN_LEFT_SHOULDER: u16 = 0x0100;
pub const BTN_RIGHT_SHOULDER: u16 = 0x0200;
pub const BTN_GUIDE: u16 = 0x0400;
pub const BTN_A: u16 = 0x1000;
pub const BTN_B: u16 = 0x2000;
pub const BTN_X: u16 = 0x4000;
pub const BTN_Y: u16 = 0x8000;

/// `X360_REPORT` from `Client.h`. `#[repr(C)]`, 12 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XInputReport {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub thumb_lx: i16,
    pub thumb_ly: i16,
    pub thumb_rx: i16,
    pub thumb_ry: i16,
}

/// `VIGEM_ERROR_NONE` from Client.h — success is *not* zero.
const VIGEM_ERROR_NONE: u32 = 0x2000_0000;

type FnAlloc = unsafe extern "system" fn() -> *mut c_void;
type FnFree = unsafe extern "system" fn(*mut c_void);
type FnConnect = unsafe extern "system" fn(*mut c_void) -> u32;
type FnTargetOp = unsafe extern "system" fn(*mut c_void, *mut c_void) -> u32;
type FnTargetUpdate = unsafe extern "system" fn(*mut c_void, *mut c_void, XInputReport) -> u32;

struct VigemApi {
    alloc: FnAlloc,
    free: FnFree,
    connect: FnConnect,
    disconnect: FnFree,
    target_free: FnFree,
    target_x360_alloc: FnAlloc,
    target_add: FnTargetOp,
    target_remove: FnTargetOp,
    target_x360_update: FnTargetUpdate,
}

fn load_api() -> Result<VigemApi, String> {
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

    let dll_name: Vec<u16> = std::ffi::OsStr::new("ViGEmClient.dll")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: dll_name is a valid null-terminated wide string for the call.
    let lib = unsafe { LoadLibraryW(dll_name.as_ptr()) };
    if lib.is_null() {
        return Err("ViGEmClient.dll not found — install the ViGEmBus driver \
             (https://github.com/nefarius/ViGEmBus, ViGEmBus 1.17+) and restart translation."
            .to_string());
    }

    // SAFETY: `lib` is a valid module handle; names are static C strings.
    unsafe fn get<T>(lib: *mut c_void, name: &str) -> Result<T, String> {
        use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
        let c_name = CString::new(name).expect("static export name");
        let proc = GetProcAddress(lib, c_name.as_ptr() as *const u8)
            .ok_or_else(|| format!("ViGEmClient.dll is missing export {name}"))?;
        Ok(std::mem::transmute_copy(&proc))
    }

    Ok(VigemApi {
        alloc: unsafe { get(lib, "vigem_alloc")? },
        free: unsafe { get(lib, "vigem_free")? },
        connect: unsafe { get(lib, "vigem_connect")? },
        disconnect: unsafe { get(lib, "vigem_disconnect")? },
        target_free: unsafe { get(lib, "vigem_target_free")? },
        target_x360_alloc: unsafe { get(lib, "vigem_target_x360_alloc")? },
        target_add: unsafe { get(lib, "vigem_target_add")? },
        target_remove: unsafe { get(lib, "vigem_target_remove")? },
        target_x360_update: unsafe { get(lib, "vigem_target_x360_update")? },
    })
}

fn err_text(what: &str, code: u32) -> String {
    format!("{what} failed: {} (0x{code:08X})", error_name(code))
}

/// Check that the ViGEmBus client library is present *and* can reach the
/// bus driver. Safe to call once at startup.
pub fn probe() -> Result<(), String> {
    let api = load_api()?;
    // SAFETY: pointers are produced/consumed only by ViGEm itself.
    unsafe {
        let client = (api.alloc)();
        if client.is_null() {
            return Err(
                "vigem_alloc() returned null — ViGEmBus driver present but not responding.".into(),
            );
        }
        let err = (api.connect)(client);
        if err != VIGEM_ERROR_NONE {
            (api.free)(client);
            return Err(err_text("vigem_connect", err));
        }
        (api.disconnect)(client);
        (api.free)(client);
    }
    Ok(())
}

pub fn error_name(code: u32) -> &'static str {
    match code {
        0x2000_0000 => "VIGEM_ERROR_NONE",
        0xE000_0001 => "VIGEM_ERROR_BUS_NOT_FOUND (is ViGEmBus installed and running?)",
        0xE000_0002 => "VIGEM_ERROR_NO_FREE_SLOT",
        0xE000_0003 => "VIGEM_ERROR_INVALID_TARGET",
        0xE000_0004 => "VIGEM_ERROR_REMOVAL_FAILED",
        0xE000_0005 => "VIGEM_ERROR_ALREADY_CONNECTED",
        0xE000_0006 => "VIGEM_ERROR_TARGET_UNINITIALIZED",
        0xE000_0007 => "VIGEM_ERROR_TARGET_NOT_PLUGGED_IN",
        0xE000_0008 => "VIGEM_ERROR_BUS_VERSION_MISMATCH",
        0xE000_0009 => "VIGEM_ERROR_BUS_ACCESS_FAILED",
        0xE000_0010 => "VIGEM_ERROR_CALLBACK_ALREADY_REGISTERED",
        0xE000_0011 => "VIGEM_ERROR_CALLBACK_NOT_FOUND",
        0xE000_0012 => "VIGEM_ERROR_BUS_ALREADY_CONNECTED",
        0xE000_0013 => "VIGEM_ERROR_BUS_INVALID_HANDLE",
        0xE000_0014 => "VIGEM_ERROR_XUSB_USERINDEX_OUT_OF_RANGE",
        0xE000_0015 => "VIGEM_ERROR_INVALID_PARAMETER",
        0xE000_0016 => "VIGEM_ERROR_NOT_SUPPORTED",
        0xE000_0017 => "VIGEM_ERROR_WINAPI",
        0xE000_0018 => "VIGEM_ERROR_TIMED_OUT",
        0xE000_0019 => "VIGEM_ERROR_IS_DISPOSING",
        _ => "unknown ViGEm error",
    }
}

/// One registered virtual XInput controller. Created, used and dropped
/// entirely on the input-worker thread; never shared between threads.
pub struct VirtualPad {
    api: VigemApi,
    client: *mut c_void,
    target: *mut c_void,
}

impl VirtualPad {
    pub fn create() -> Result<Self, String> {
        let api = load_api()?;
        // SAFETY: calls go through the tested client exports, pointers are
        // only ever produced/consumed by ViGEm itself.
        unsafe {
            let client = (api.alloc)();
            if client.is_null() {
                return Err("vigem_alloc() returned null.".into());
            }
            let err = (api.connect)(client);
            if err != VIGEM_ERROR_NONE {
                (api.free)(client);
                return Err(err_text("vigem_connect", err));
            }
            let target = (api.target_x360_alloc)();
            if target.is_null() {
                (api.disconnect)(client);
                (api.free)(client);
                return Err("vigem_target_x360_alloc() returned null.".into());
            }
            let err = (api.target_add)(client, target);
            if err != VIGEM_ERROR_NONE {
                (api.target_free)(target);
                (api.disconnect)(client);
                (api.free)(client);
                return Err(err_text("vigem_target_add", err));
            }
            Ok(Self {
                api,
                client,
                target,
            })
        }
    }

    pub fn update(&self, report: XInputReport) -> Result<(), u32> {
        // SAFETY: client/target are the live registered pair for `&self`.
        let err = unsafe { (self.api.target_x360_update)(self.client, self.target, report) };
        if err == VIGEM_ERROR_NONE {
            Ok(())
        } else {
            Err(err)
        }
    }
}

impl Drop for VirtualPad {
    fn drop(&mut self) {
        // SAFETY: only called once, on the owning thread, with the pointers
        // produced by VirtualPad::create.
        unsafe {
            if !self.target.is_null() {
                (self.api.target_remove)(self.client, self.target);
                (self.api.target_free)(self.target);
            }
            if !self.client.is_null() {
                (self.api.disconnect)(self.client);
                (self.api.free)(self.client);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_layout_matches_client_h() {
        // USHORT + UCHAR + UCHAR + 4*SHORT, alignment 2.
        assert_eq!(std::mem::size_of::<XInputReport>(), 12);
    }
}
