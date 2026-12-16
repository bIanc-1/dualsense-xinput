//! System tray, implemented directly on Win32 (`Shell_NotifyIconW`).
//!
//! A tiny dedicated thread owns a hidden message window and blocks in
//! `GetMessageW` — zero CPU while idle. It only wakes to (a) forward a
//! left/right-click on the icon to the UI thread, which toggles the compact
//! minimal, easy-to-use tray flyout, (b) refresh the tooltip / icon when translation turns
//! On/Off, or (c) quit. Clicking the icon also reports the current work area
//! (excluding the taskbar) in physical pixels so the flyout can be placed
//! right above the tray area.
//!
//! The tooltip and icon (vivid = On, dimmed = Off) always reflect the current
//! translation state. Hand-rolling this avoids pulling in `tray-icon` +
//! `muda` and their version pairing for what is ultimately one icon.

use std::sync::{mpsc::Sender, Mutex, OnceLock};
use std::thread::JoinHandle;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    /// Left- or right-click on the tray icon. `work_right` / `work_bottom`
    /// are the bottom-right corner of the primary work area in physical
    /// pixels (the region above the taskbar).
    ToggleFlyout { work_right: i32, work_bottom: i32 },
}

const WM_TRAYICON: u32 = 0x800 + 1;
/// `WM_APP + 1`: refresh tooltip / icon on the tray thread.
const WM_APP_REFRESH: u32 = 0x8000 + 1;
const WM_CLOSE: u32 = 0x0010;
const WM_DESTROY: u32 = 0x0002;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_CONTEXTMENU: u32 = 0x007B;

#[derive(Clone, Debug, PartialEq, Eq)]
struct TrayState {
    active: bool,
    detail: String,
}

static ACTION_TX: OnceLock<Mutex<Sender<TrayAction>>> = OnceLock::new();
static UI_CTX: OnceLock<egui::Context> = OnceLock::new();
static TRAY_HWND: Mutex<usize> = Mutex::new(0);
static STATE: Mutex<Option<TrayState>> = Mutex::new(None);
/// `(icon_on, icon_off)` HICON handles owned by the tray thread.
static ICONS: Mutex<(usize, usize)> = Mutex::new((0, 0));

/// Update the translation On/Off state shown by the tray tooltip, the icon
/// (vivid when On, dimmed when Off) and the menu status line. Cheap no-op
/// when nothing changed; only crosses threads on an actual change.
pub fn set_status(active: bool, detail: String) {
    let new = TrayState { active, detail };
    let changed = {
        let mut slot = STATE.lock().unwrap_or_else(|p| p.into_inner());
        if slot.as_ref() != Some(&new) {
            *slot = Some(new);
            true
        } else {
            false
        }
    };
    if changed {
        let hwnd = *TRAY_HWND.lock().unwrap_or_else(|p| p.into_inner());
        if hwnd != 0 {
            use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;
            // SAFETY: hwnd is our own tray message window until WM_CLOSE.
            unsafe {
                PostMessageW(
                    hwnd as windows_sys::Win32::Foundation::HWND,
                    WM_APP_REFRESH,
                    0,
                    0,
                );
            }
        }
    }
}

fn state() -> TrayState {
    STATE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .unwrap_or(TrayState {
            active: false,
            detail: String::new(),
        })
}

fn tooltip(s: &TrayState) -> String {
    format!(
        "DualSense → Xbox 360 — Translation: {}",
        if s.active { "On" } else { "Off" }
    )
}

fn send_action(action: TrayAction) {
    if let Some(tx) = ACTION_TX.get() {
        let _ = tx.lock().unwrap_or_else(|p| p.into_inner()).send(action);
    }
    if let Some(ctx) = UI_CTX.get() {
        // Wake the UI even when the window is hidden in the tray.
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

pub struct TrayHandle {
    hwnd: usize,
    thread: Option<JoinHandle<()>>,
}

impl TrayHandle {
    /// Post `WM_CLOSE` to the tray window and join its thread. Fast:
    /// the thread is blocked in `GetMessageW` and wakes immediately.
    pub fn shutdown(mut self) {
        if self.hwnd != 0 {
            use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;
            let hwnd = self.hwnd as windows_sys::Win32::Foundation::HWND;
            // SAFETY: hwnd was produced by our own tray thread.
            unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn spawn(tx: Sender<TrayAction>, ctx: egui::Context) -> Option<TrayHandle> {
    let _ = ACTION_TX.set(Mutex::new(tx));
    let _ = UI_CTX.set(ctx);
    let thread = std::thread::Builder::new()
        .name("tray".to_string())
        .spawn(thread_main)
        .ok()?;
    // Brief wait for the window to exist so `shutdown()` has an HWND.
    for _ in 0..200 {
        let hwnd = *TRAY_HWND.lock().unwrap_or_else(|p| p.into_inner());
        if hwnd != 0 {
            return Some(TrayHandle {
                hwnd,
                thread: Some(thread),
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    Some(TrayHandle {
        hwnd: 0,
        thread: Some(thread),
    })
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Build a small gamepad-ish tray icon pixel by pixel (no bundled .ico).
/// `active = true` is the vivid (translating) icon; `active = false` is a
/// dimmed monochrome variant shown while translation is Off.
/// Falls back to the stock application icon if GDI refuses.
fn create_icon(active: bool) -> windows_sys::Win32::UI::WindowsAndMessaging::HICON {
    use windows_sys::Win32::Graphics::Gdi::*;
    // SAFETY: the whole function is GDI calls guarded by null checks.
    unsafe {
        let (w, h) = (32i32, 32i32);
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(
            std::ptr::null_mut(),
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        if color.is_null() || bits.is_null() {
            return stock_icon();
        }
        // Fill BGRA pixels: rounded-rect body, two sticks, d-pad, ABXY dots.
        let px = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        let inside_rounded = |x: i32, y: i32| {
            let (x0, x1, y0, y1, r) = (2, 29, 10, 23, 5);
            if x < x0 || x > x1 || y < y0 || y > y1 {
                return false;
            }
            let cx = x.clamp(x0 + r, x1 - r);
            let cy = y.clamp(y0 + r, y1 - r);
            (x - cx) * (x - cx) + (y - cy) * (y - cy) <= r * r
        };
        let disc = |x: i32, y: i32, cx: i32, cy: i32, r: i32| {
            (x - cx) * (x - cx) + (y - cy) * (y - cy) <= r * r
        };
        let (stick, dpad, face, body): ((u8, u8, u8), (u8, u8, u8), (u8, u8, u8), (u8, u8, u8)) =
            if active {
                (
                    (120, 130, 145),
                    (90, 200, 250),
                    (250, 90, 110),
                    (38, 44, 54),
                )
            } else {
                // Dimmed / desaturated while translation is Off.
                (
                    (104, 106, 112),
                    (104, 106, 112),
                    (104, 106, 112),
                    (40, 41, 45),
                )
            };
        for y in 0..h {
            for x in 0..w {
                let (r, g, b, a): (u8, u8, u8, u8) =
                    if disc(x, y, 10, 17, 3) || disc(x, y, 21, 18, 3) {
                        (stick.0, stick.1, stick.2, 255) // sticks
                    } else if (x >= 6 && x <= 8 && y >= 13 && y <= 19)
                        || (x >= 4 && x <= 10 && y >= 15 && y <= 17)
                    {
                        (dpad.0, dpad.1, dpad.2, 255) // d-pad
                    } else if disc(x, y, 24, 13, 2)
                        || disc(x, y, 26, 17, 2)
                        || disc(x, y, 22, 17, 2)
                        || disc(x, y, 24, 21, 2)
                    {
                        (face.0, face.1, face.2, 255) // face buttons
                    } else if inside_rounded(x, y) {
                        (body.0, body.1, body.2, 255) // body
                    } else {
                        (0, 0, 0, 0)
                    };
                let i = ((y * w + x) * 4) as usize;
                px[i] = b;
                px[i + 1] = g;
                px[i + 2] = r;
                px[i + 3] = a;
            }
        }
        let mask_bits = vec![0u8; (w as usize) * (h as usize) / 8];
        let mask = CreateBitmap(w, h, 1, 1, mask_bits.as_ptr() as *const std::ffi::c_void);
        if mask.is_null() {
            DeleteObject(color as _);
            return stock_icon();
        }
        let mut info: windows_sys::Win32::UI::WindowsAndMessaging::ICONINFO = std::mem::zeroed();
        info.fIcon = 1;
        info.hbmMask = mask;
        info.hbmColor = color;
        let icon = windows_sys::Win32::UI::WindowsAndMessaging::CreateIconIndirect(&info);
        DeleteObject(mask as _);
        DeleteObject(color as _);
        if icon.is_null() {
            stock_icon()
        } else {
            icon
        }
    }
}

fn stock_icon() -> windows_sys::Win32::UI::WindowsAndMessaging::HICON {
    use windows_sys::Win32::UI::WindowsAndMessaging::{LoadIconW, IDI_APPLICATION};
    // SAFETY: IDI_APPLICATION is a built-in resource, null instance is valid.
    unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) }
}

fn copy_tip(nid: &mut windows_sys::Win32::UI::Shell::NOTIFYICONDATAW, tip: &str) {
    let buf = wide(tip);
    let n = buf.len().min(nid.szTip.len() - 1);
    nid.szTip[..n].copy_from_slice(&buf[..n]);
    nid.szTip[n] = 0;
}

/// Re-apply the tooltip and On/Off icon to the existing tray notification.
unsafe fn refresh_tray_icon(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_TIP, NIM_MODIFY, NOTIFYICONDATAW,
    };
    let s = state();
    let (on, off) = *ICONS.lock().unwrap_or_else(|p| p.into_inner());
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_ICON | NIF_TIP;
    nid.hIcon = (if s.active { on } else { off }) as *mut std::ffi::c_void;
    copy_tip(&mut nid, &tooltip(&s));
    // SAFETY: nid is fully initialized and owned by this frame.
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &mut nid);
    }
}

fn thread_main() {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::{
        SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyIcon, DispatchMessageW, GetMessageW, RegisterClassW,
        TranslateMessage, HWND_MESSAGE, WNDCLASSW,
    };

    // The main window thread (winit) is per-monitor DPI aware, but a fresh
    // thread can default to DPI-unaware. Match the main thread so cursor
    // coordinates, popup menu placement and font scaling are all in real
    // pixels and stay crisp at 125–200% display scaling.
    // SAFETY: plain user32 thread-context switch; returning the old context
    // is not needed since this thread is dedicated to the tray.
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    // SAFETY: standard Win32 window + message-loop boilerplate, all handles
    // null-checked, window class/strings kept alive for the thread's life.
    unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null());
        let class_name = wide("DualSenseXInputTray");
        let win_title = wide("DualSense XInput");

        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(tray_wndproc);
        wc.hInstance = hinstance;
        wc.lpszClassName = class_name.as_ptr();
        if RegisterClassW(&wc) == 0 {
            return;
        }

        let hwnd: HWND = CreateWindowExW(
            0,
            class_name.as_ptr(),
            win_title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }

        let icon_on = create_icon(true);
        let icon_off = create_icon(false);
        let have_pair = !icon_on.is_null() && !icon_off.is_null();
        *ICONS.lock().unwrap_or_else(|p| p.into_inner()) = (icon_on as usize, icon_off as usize);

        let s = state();
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAYICON;
        nid.hIcon = if s.active { icon_on } else { icon_off };
        copy_tip(&mut nid, &tooltip(&s));

        Shell_NotifyIconW(NIM_ADD, &mut nid);

        // Publish the HWND last so early `set_status` calls can post safely.
        *TRAY_HWND.lock().unwrap_or_else(|p| p.into_inner()) = hwnd as usize;

        let mut msg: windows_sys::Win32::UI::WindowsAndMessaging::MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        *TRAY_HWND.lock().unwrap_or_else(|p| p.into_inner()) = 0;
        Shell_NotifyIconW(NIM_DELETE, &mut nid);
        // Destroy both procedurally created icons (never the shared stock one).
        if have_pair {
            DestroyIcon(icon_on);
            DestroyIcon(icon_off);
        }
    }
}

/// Read the primary work area (screen minus taskbar) in physical pixels and
/// ask the UI thread to toggle the flyout anchored to its bottom-right corner.
fn send_toggle_flyout() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SystemParametersInfoW, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA,
    };
    // SAFETY: both calls only write into stack-owned values; failures fall
    // back to the full primary screen metrics.
    let (work_right, work_bottom) = unsafe {
        let mut rect: windows_sys::Win32::Foundation::RECT = std::mem::zeroed();
        let ok = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            &mut rect as *mut _ as *mut std::ffi::c_void,
            0,
        );
        if ok != 0 && rect.right > rect.left && rect.bottom > rect.top {
            (rect.right, rect.bottom)
        } else {
            (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN))
        }
    };
    send_action(TrayAction::ToggleFlyout {
        work_right,
        work_bottom,
    });
}

unsafe extern "system" fn tray_wndproc(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    _wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, DestroyWindow, PostQuitMessage,
    };
    match msg {
        WM_TRAYICON => match lparam as u32 {
            // Left-click and right-click both toggle the borderless flyout,
            // anchored above the taskbar near the tray area.
            WM_LBUTTONUP | WM_RBUTTONUP | WM_CONTEXTMENU => send_toggle_flyout(),
            _ => {}
        },
        WM_APP_REFRESH => {
            // SAFETY: hwnd is our tray message window.
            unsafe { refresh_tray_icon(hwnd) };
            return 0;
        }
        WM_CLOSE => {
            // SAFETY: hwnd is our tray window.
            unsafe { DestroyWindow(hwnd) };
            return 0;
        }
        WM_DESTROY => {
            // SAFETY: standard thread-queue quit.
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        _ => {}
    }
    // SAFETY: forwarding unhandled messages to the default procedure.
    unsafe { DefWindowProcW(hwnd, msg, _wparam, lparam) }
}
