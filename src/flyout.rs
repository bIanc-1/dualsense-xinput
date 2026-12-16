//! Minimal, easy-to-use, borderless dark tray flyout rendered as a deferred egui
//! viewport.
//!
//! The native window exists only while the flyout is open: the root `App`
//! calls `show_viewport_deferred` each frame while `flyout_open` is true and
//! simply stops calling it when closed, at which point eframe destroys the
//! window. No idle rendering, repaint timer or hidden HWND remains.
//!
//! All state crosses between the flyout and the root app through
//! [`FlyoutBridge`] (atomics + tiny mutex-guarded queues) and the input worker
//! state in [`Shared`]. The flyout asks for a 300 ms status refresh only while
//! visible.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, Context, CursorIcon, FontId, Layout, Margin, Pos2, Rect,
    RichText, Sense, Stroke, Ui, Vec2, ViewportClass,
};

use crate::input_worker::Shared;
use crate::mapper::LightbarColor;
use crate::widgets::{self, BG, CARD_BORDER, FAINT, FIELD, FIELD_HOVER, GREEN, MUTED, RED, TEXT};

// -- Viewport geometry ------------------------------------------------------

pub const WINDOW_TITLE: &str = "DualSense Flyout";
/// Logical (point) size of the flyout. Height is measured to fit the content
/// exactly (no scrollbar, no dead space).
pub const WIDTH: f32 = 300.0;
pub const HEIGHT: f32 = 342.0;
const REFRESH_MS: u64 = 300;
/// A click on the tray icon first takes focus away from the flyout (focus-loss
/// dismiss) and then delivers the tray click. Within this window that click is
/// treated as the "toggle off" half of the same gesture instead of reopening.
const DISMISS_GUARD_MS: u64 = 320;

pub fn viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("dsx_tray_flyout")
}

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
    active: AtomicBool,
    prefs: Mutex<LightbarPrefs>,
    requests: Mutex<Vec<FlyoutRequest>>,
    focused_once: AtomicBool,
    dwm_applied: AtomicBool,
    last_dismiss: Mutex<Option<Instant>>,
}

impl FlyoutBridge {
    pub fn new(shared: Arc<Shared>, color: LightbarColor, brightness: u8) -> Arc<Self> {
        Arc::new(Self {
            shared,
            active: AtomicBool::new(false),
            prefs: Mutex::new(LightbarPrefs {
                color,
                brightness: brightness.min(100),
            }),
            requests: Mutex::new(Vec::new()),
            focused_once: AtomicBool::new(false),
            dwm_applied: AtomicBool::new(false),
            last_dismiss: Mutex::new(None),
        })
    }

    pub fn set_active(&self, active: bool) {
        self.active.store(active, Ordering::Relaxed);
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

    fn push_request(&self, req: FlyoutRequest) {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(req);
    }

    /// Drain every request queued by the flyout since the last root frame.
    pub fn take_requests(&self) -> Vec<FlyoutRequest> {
        std::mem::take(&mut *self.requests.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Called by the root right before showing the viewport for a new session.
    pub fn prepare_open(&self) {
        self.focused_once.store(false, Ordering::Relaxed);
        self.dwm_applied.store(false, Ordering::Relaxed);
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

fn wake_root(ctx: &Context) {
    ctx.request_repaint_of(egui::ViewportId::ROOT);
    // Optimistic repaint of the flyout itself (e.g. a swatch highlight).
    ctx.request_repaint();
}

// -- Win11 rounded corners / frame tint (best effort) ----------------------

#[cfg(windows)]
fn apply_window_chrome() -> bool {
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let title: Vec<u16> = WINDOW_TITLE
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: title is a NUL-terminated UTF-16 buffer for the duration of the
    // call; attribute pointers reference stack values of the given size.
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if hwnd.is_null() {
            return false;
        }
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
        // Even if the OS build does not support the attributes, don't retry.
        true
    }
}

#[cfg(not(windows))]
fn apply_window_chrome() -> bool {
    true
}

// -- Viewport callback ------------------------------------------------------

/// Called by eframe whenever the flyout viewport needs to paint or react.
pub fn render(ctx: &Context, class: ViewportClass, bridge: Arc<FlyoutBridge>) {
    if !bridge.dwm_applied.load(Ordering::Relaxed) && apply_window_chrome() {
        bridge.dwm_applied.store(true, Ordering::Relaxed);
    }

    // Close on focus loss (click outside / taskbar click) or an explicit close
    // request. `focused_once` avoids dismissing before the new window has
    // received focus for the first time.
    let focused = ctx.input(|i| i.viewport().focused);
    if focused == Some(true) {
        bridge.focused_once.store(true, Ordering::Relaxed);
    }
    let close_requested = ctx.input(|i| i.viewport().close_requested());
    let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    if close_requested
        || escape
        || (bridge.focused_once.load(Ordering::Relaxed) && focused == Some(false))
    {
        bridge.push_request(FlyoutRequest::Dismiss);
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    // Only while open: keep battery/connection/translation state fresh at a
    // relaxed ~3 fps. Nothing is scheduled once the viewport is destroyed.
    ctx.request_repaint_after(Duration::from_millis(REFRESH_MS));

    match class {
        ViewportClass::Deferred => {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::none()
                        .fill(BG)
                        .inner_margin(Margin::same(14.0)),
                )
                .show(ctx, |ui| content(ui, &bridge));
        }
        _ => {
            // Fallback for backends without multi-viewport support: an
            // undecorated floating window inside the parent viewport.
            egui::Window::new(WINDOW_TITLE)
                .title_bar(false)
                .resizable(false)
                .collapsible(false)
                .fixed_size(Vec2::new(WIDTH, HEIGHT))
                .show(ctx, |ui| content(ui, &bridge));
        }
    }
}

fn content(ui: &mut Ui, bridge: &Arc<FlyoutBridge>) {
    let state = bridge.shared.snapshot();
    let active = bridge.active.load(Ordering::Relaxed);
    let mut prefs = bridge.prefs();
    let ctx = ui.ctx().clone();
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
        wake_root(&ctx);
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
                wake_root(&ctx);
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
            wake_root(&ctx);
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
        wake_root(&ctx);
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
        wake_root(&ctx);
    }
}
