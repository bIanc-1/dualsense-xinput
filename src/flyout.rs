//! Minimal, easy-to-use, borderless dark tray flyout.
//!
//! The flyout's native window is created on demand by the host event loop
//! (see `host.rs`) and destroyed when dismissed — no idle rendering, repaint
//! timer or hidden window remains.
//!
//! All state crosses between the flyout window and the root app through
//! [`FlyoutBridge`] (atomics + tiny mutex-guarded queues) and the input worker
//! state in [`Shared`]. The flyout refreshes status every 300 ms only while
//! visible.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{
    self, Align, Align2, Color32, Context, CursorIcon, FontId, Layout, Margin, Pos2, Rect,
    RichText, Sense, Stroke, Ui, Vec2,
};

use crate::input_worker::Shared;
use crate::mapper::LightbarColor;
use crate::waker::Waker;
use crate::widgets::{self, BG, CARD_BORDER, FAINT, FIELD, FIELD_HOVER, GREEN, MUTED, RED, TEXT};

// -- Window geometry --------------------------------------------------------

pub const WINDOW_TITLE: &str = "DualSense Flyout";
/// Logical (point) size of the flyout. Height is measured to fit the content
/// exactly (no scrollbar, no dead space).
pub const WIDTH: f32 = 300.0;
pub const HEIGHT: f32 = 342.0;
/// Status refresh interval while the flyout is open (~3 fps).
pub const REFRESH_MS: u64 = 300;
/// A click on the tray icon first takes focus away from the flyout (focus-loss
/// dismiss) and then delivers the tray click. Within this window that click is
/// treated as the "toggle off" half of the same gesture instead of reopening.
const DISMISS_GUARD_MS: u64 = 320;

// -- Shared bridge ----------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LightbarPrefs {
    pub color: LightbarColor,
    pub brightness: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlyoutRequest {
    ToggleTranslation,
    ShowMain,
    Quit,
    SetLightbar(LightbarPrefs),
    Dismiss,
}

pub struct FlyoutBridge {
    shared: Arc<Shared>,
    waker: Waker,
    active: AtomicBool,
    prefs: Mutex<LightbarPrefs>,
    requests: Mutex<Vec<FlyoutRequest>>,
    repaint_flyout: AtomicBool,
    last_dismiss: Mutex<Option<Instant>>,
}

impl FlyoutBridge {
    pub fn new(
        shared: Arc<Shared>,
        waker: Waker,
        color: LightbarColor,
        brightness: u8,
    ) -> Arc<Self> {
        Arc::new(Self {
            shared,
            waker,
            active: AtomicBool::new(false),
            prefs: Mutex::new(LightbarPrefs {
                color,
                brightness: brightness.min(100),
            }),
            requests: Mutex::new(Vec::new()),
            repaint_flyout: AtomicBool::new(false),
            last_dismiss: Mutex::new(None),
        })
    }

    pub fn active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    pub fn set_active(&self, active: bool) {
        if self.active.swap(active, Ordering::Relaxed) != active {
            self.request_flyout_repaint();
        }
    }

    pub fn set_prefs(&self, color: LightbarColor, brightness: u8) {
        let new = LightbarPrefs {
            color,
            brightness: brightness.min(100),
        };
        let mut p = self.prefs.lock().unwrap_or_else(|e| e.into_inner());
        if *p != new {
            *p = new;
        }
    }

    fn prefs(&self) -> LightbarPrefs {
        *self.prefs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ask the host to repaint the flyout window on its next loop turn.
    pub fn request_flyout_repaint(&self) {
        self.repaint_flyout.store(true, Ordering::Release);
    }

    pub fn take_flyout_repaint(&self) -> bool {
        self.repaint_flyout.swap(false, Ordering::AcqRel)
    }

    pub fn push_request(&self, req: FlyoutRequest) {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(req);
        self.waker.wake();
    }

    /// Drain every request queued by the flyout since the last root frame.
    pub fn take_requests(&self) -> Vec<FlyoutRequest> {
        std::mem::take(&mut *self.requests.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn record_dismiss(&self) {
        *self.last_dismiss.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }

    pub fn dismissed_recently(&self) -> bool {
        self.last_dismiss
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|t| t.elapsed() < Duration::from_millis(DISMISS_GUARD_MS))
            .unwrap_or(false)
    }
}

// -- Win11 rounded corners / frame tint (best effort) ----------------------

/// Apply rounded corners, dark frame and a 1px border matching the UI to the
/// borderless flyout window. `hwnd` is the native window handle.
#[cfg(windows)]
pub fn apply_window_chrome(hwnd: *mut std::ffi::c_void) {
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    };
    if hwnd.is_null() {
        return;
    }
    // SAFETY: `hwnd` is our own live top-level window; attribute pointers
    // reference stack values of the stated size.
    unsafe {
        let pref: i32 = DWMWCP_ROUND;
        let hr = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &pref as *const i32 as *const std::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );
        if hr >= 0 {
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                &dark as *const i32 as *const std::ffi::c_void,
                std::mem::size_of::<i32>() as u32,
            );
            // COLORREF 0x00BBGGRR matching the 1px CARD_BORDER (#2E2E33).
            let border: u32 = 0x0033_2E2E;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR as u32,
                &border as *const u32 as *const std::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

#[cfg(not(windows))]
pub fn apply_window_chrome(_hwnd: *mut std::ffi::c_void) {}

// -- Drawing ----------------------------------------------------------------

/// Paint the flyout into `ctx` (a context dedicated to the flyout window).
pub fn draw(ctx: &Context, bridge: &Arc<FlyoutBridge>) {
    egui::CentralPanel::default()
        .frame(
            egui::Frame::none()
                .fill(BG)
                .inner_margin(Margin::same(14.0)),
        )
        .show(ctx, |ui| content(ui, bridge));
}

fn content(ui: &mut Ui, bridge: &Arc<FlyoutBridge>) {
    let state = bridge.shared.snapshot();
    let active = bridge.active();
    let mut prefs = bridge.prefs();
    let connected = state.ds_connected;

    // -- Header: device name + connection / battery subtitle ----------------
    let title = if connected {
        "DUALSENSE"
    } else {
        "DISCONNECTED"
    };
    ui.label(
        RichText::new(title)
            .size(15.0)
            .strong()
            .color(if connected { TEXT } else { MUTED }),
    );
    ui.add_space(4.0);

    let mode = if connected {
        if state.ds_label.contains("Bluetooth") {
            "BLUETOOTH"
        } else if state.ds_label.contains("USB") {
            "USB"
        } else {
            "HID"
        }
    } else {
        "NO DEVICE"
    };
    let icon_color = if connected { GREEN } else { FAINT };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let (icon_rect, _) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), Sense::hover());
        widgets::paint_connection_icon(ui.painter(), icon_rect, mode, icon_color);
        ui.label(RichText::new(mode).size(11.0).strong().color(if connected {
            MUTED
        } else {
            FAINT
        }));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let pct = state.battery_percent.filter(|_| connected);
            let pct_text = pct.map(|p| format!("{p}%")).unwrap_or_else(|| "--".into());
            ui.label(RichText::new(pct_text).size(11.0).color(if pct.is_some() {
                MUTED
            } else {
                FAINT
            }));
            let (bat_rect, _) = ui.allocate_exact_size(Vec2::new(20.0, 10.0), Sense::hover());
            widgets::paint_battery(
                ui.painter(),
                bat_rect,
                pct,
                connected && state.charging == Some(true),
            );
        });
    });

    ui.add_space(10.0);
    widgets::divider(ui);
    ui.add_space(10.0);

    // -- Translation toggle row (entire row is clickable) -------------------
    let (row_rect, row_resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::click());
    let row_resp = row_resp.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(row_rect) {
        let p = ui.painter();
        let fill = if row_resp.hovered() {
            FIELD_HOVER
        } else {
            FIELD
        };
        widgets::paint_squircle(p, row_rect, 10.0, fill, Stroke::new(1.0_f32, CARD_BORDER));
        let galley = p.layout_no_wrap("Translation".to_owned(), FontId::proportional(13.5), TEXT);
        p.galley(
            Pos2::new(
                row_rect.left() + 12.0,
                row_rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            TEXT,
        );
        let toggle_rect = Rect::from_min_size(
            Pos2::new(row_rect.right() - 12.0 - 40.0, row_rect.center().y - 12.0),
            Vec2::new(40.0, 24.0),
        );
        widgets::paint_toggle(p, toggle_rect, active);
        p.text(
            Pos2::new(toggle_rect.left() - 8.0, row_rect.center().y),
            Align2::RIGHT_CENTER,
            if active { "ON" } else { "OFF" },
            FontId::proportional(11.5),
            if active { GREEN } else { MUTED },
        );
    }
    if row_resp.clicked() {
        bridge.push_request(FlyoutRequest::ToggleTranslation);
        bridge.request_flyout_repaint();
    }

    // -- Lightbar: presets + brightness -------------------------------------
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Lightbar").size(12.5).strong().color(TEXT));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(format!("{}%", prefs.brightness))
                    .size(11.5)
                    .color(MUTED),
            );
        });
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for color in LightbarColor::ALL {
            let selected = prefs.color == color;
            if widgets::color_swatch(ui, color, selected)
                .on_hover_text(color.label())
                .clicked()
            {
                prefs.color = color;
                bridge.set_prefs(prefs.color, prefs.brightness);
                bridge.push_request(FlyoutRequest::SetLightbar(prefs));
                bridge.request_flyout_repaint();
            }
        }
    });
    ui.add_space(6.0);
    let mut brightness = prefs.brightness as f32;
    if widgets::squircle_slider(ui, &mut brightness, 0.0..=100.0, ui.available_width()) {
        let b = brightness.round().clamp(0.0, 100.0) as u8;
        if b != prefs.brightness {
            prefs.brightness = b;
            bridge.set_prefs(prefs.color, prefs.brightness);
            bridge.push_request(FlyoutRequest::SetLightbar(prefs));
            bridge.request_flyout_repaint();
        }
    }

    // -- Open Settings row ---------------------------------------------------
    ui.add_space(10.0);
    let (open_rect, open_resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
    let open_resp = open_resp.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(open_rect) {
        let p = ui.painter();
        let fill = if open_resp.hovered() {
            FIELD_HOVER
        } else {
            FIELD
        };
        widgets::paint_squircle(p, open_rect, 9.0, fill, Stroke::new(1.0_f32, CARD_BORDER));
        let galley = p.layout_no_wrap("Open Settings".to_owned(), FontId::proportional(12.5), TEXT);
        p.galley(
            Pos2::new(
                open_rect.left() + 12.0,
                open_rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            TEXT,
        );
        widgets::paint_chevron_right(
            p,
            Pos2::new(open_rect.right() - 13.0, open_rect.center().y),
            MUTED,
        );
    }
    if open_resp.clicked() {
        bridge.push_request(FlyoutRequest::ShowMain);
    }

    ui.add_space(10.0);
    widgets::divider(ui);
    ui.add_space(10.0);

    // -- Footer: Quit --------------------------------------------------------
    let (quit_rect, quit_resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
    let quit_resp = quit_resp.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(quit_rect) {
        let p = ui.painter();
        if quit_resp.hovered() {
            widgets::paint_squircle(
                p,
                quit_rect,
                8.0,
                Color32::from_rgb(46, 28, 30),
                Stroke::new(1.0_f32, Color32::from_rgb(74, 40, 42)),
            );
        }
        let galley = p.layout_no_wrap("Quit".to_owned(), FontId::proportional(12.5), RED);
        p.galley(quit_rect.center() - galley.size() / 2.0, galley, RED);
    }
    if quit_resp.clicked() {
        bridge.push_request(FlyoutRequest::Quit);
    }
}
