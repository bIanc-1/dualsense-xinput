//! Minimalist, card-based dark egui UI, plus the root logic shared with the
//! minimal, easy-to-use tray flyout (see [`crate::flyout`]).
//!
//! Rendering discipline (the "low resource" half of this app):
//! * egui is drawn by a small built-in CPU rasterizer into a softbuffer
//!   (see `src/render.rs`): no OpenGL/Vulkan driver heap, no shader cache;
//! * no continuous repaint loop — the UI redraws on interaction or when the
//!   input worker reports an actual state change (battery, connection,
//!   error); idle frames cost nothing;
//! * while minimized or hidden in the tray the event loop sleeps in
//!   `GetMessageW` (0 % CPU); background threads wake it only when state
//!   actually changes, and no window is painted;
//! * the flyout window is created on demand and destroyed when dismissed,
//!   so a closed flyout costs zero rendering or window overhead.

use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};

use egui::{self, Align, Color32, Context, Layout, Margin, RichText, Stroke};
use winit::window::{Icon, Window};

use crate::config;
use crate::flyout::{self, FlyoutBridge, FlyoutRequest, LightbarPrefs};
use crate::input_worker::{self, Shared};
use crate::mapper::{LightbarColor, Profile, TriggerCurve};
use crate::tray::{self, TrayAction, TrayHandle};
use crate::waker::Waker;
use crate::widgets::{self, ACCENT, BG, FAINT, GREEN, MUTED, ORANGE, RED, TEXT};

/// Margin (logical points) between the flyout and the work-area edges.
const FLYOUT_SCREEN_MARGIN: f32 = 12.0;

/// Native handles the root app may use to drive the main window.
pub struct MainCtl {
    pub window: Arc<Window>,
    pub waker: Waker,
}

pub struct App {
    shared: Arc<Shared>,
    stop: Option<Arc<std::sync::atomic::AtomicBool>>,
    worker: Option<std::thread::JoinHandle<()>>,
    tray: Option<TrayHandle>,
    tray_rx: mpsc::Receiver<TrayAction>,

    profile: Profile,
    presets: Vec<Profile>,
    driver_error: Option<String>,

    quit: bool,
    last_tray_status: String,
    save_error: Option<String>,

    // Flyout state (the native window exists only while `flyout_open`).
    flyout: Arc<FlyoutBridge>,
    flyout_open: bool,
    flyout_pos: (f32, f32),

    // Custom dropdown popup visibility.
    profile_open: bool,
    curve_open: bool,
}

impl App {
    pub fn new(ctx: &Context, waker: Waker) -> Self {
        widgets::install_style(ctx);

        let profile = config::load_profile();
        let shared = Arc::new(Shared::new(profile.clone()));
        let flyout = FlyoutBridge::new(
            shared.clone(),
            waker.clone(),
            profile.lightbar_color,
            profile.lightbar_brightness,
        );

        let (tray_tx, tray_rx) = mpsc::channel();
        let tray = tray::spawn(tray_tx, waker.clone());

        // Friendly pre-flight: tell the user *before* they press Start if
        // the ViGEmBus driver is missing. The worker re-checks properly
        // when translation actually starts (it may have been installed
        // since launch).
        let driver_error = crate::vigem::probe().err();

        let mut app = Self {
            shared,
            stop: None,
            worker: None,
            tray,
            tray_rx,
            profile,
            presets: Profile::presets(),
            driver_error,
            quit: false,
            last_tray_status: String::new(),
            save_error: None,
            flyout,
            flyout_open: false,
            flyout_pos: (0.0, 0.0),
            profile_open: false,
            curve_open: false,
        };

        if app.driver_error.is_none() {
            app.start_translation(&waker);
        }
        app
    }

    // -- lifecycle --------------------------------------------------------

    fn start_translation(&mut self, waker: &Waker) {
        if self.worker.is_some() {
            return;
        }
        self.shared.set_profile(self.profile.clone());
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let shared = self.shared.clone();
        let stop_for_thread = stop.clone();
        let waker_for_thread = waker.clone();
        let handle = std::thread::Builder::new()
            .name("dualsense-input".to_string())
            .spawn(move || input_worker::run(shared, stop_for_thread, waker_for_thread))
            .ok();
        if let Some(handle) = handle {
            self.stop = Some(stop);
            self.worker = Some(handle);
        }
    }

    fn stop_translation(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(handle) = self.worker.take() {
            // The worker polls `stop` every <=25 ms (sleep) or <=8 ms
            // (HID timeout), so this join returns almost immediately.
            let _ = handle.join();
        }
    }

    fn toggle_translation(&mut self, ctx: &Context, waker: &Waker) {
        if self.worker.is_some() {
            self.stop_translation();
        } else {
            self.start_translation(waker);
        }
        self.flyout.set_active(self.worker.is_some());
        if self.flyout_open {
            self.flyout.request_flyout_repaint();
        }
        ctx.request_repaint();
    }

    /// Idempotent teardown: stop the worker (unregisters the virtual pad),
    /// shut the tray thread down, persist the profile.
    pub fn cleanup(&mut self) {
        self.stop_translation();
        if let Some(tray) = self.tray.take() {
            tray.shutdown();
        }
        if let Err(e) = config::save_profile(&self.profile) {
            self.save_error = Some(e.to_string());
        }
    }

    fn quit(&mut self, ctx: &Context, ctl: &MainCtl) {
        self.quit = true;
        self.flyout_open = false;
        self.cleanup();
        let _ = ctl;
        let _ = ctx;
    }

    /// Whether the host should end the event loop and exit.
    pub fn quit_requested(&self) -> bool {
        self.quit
    }

    fn show_window(&mut self, ctx: &Context, ctl: &MainCtl) {
        let _ = ctl.window.set_visible(true);
        ctl.window.set_minimized(false);
        ctl.window.focus_window();
        ctx.request_repaint();
    }

    pub fn hide_to_tray(&mut self, ctl: &MainCtl) {
        ctl.window.set_minimized(true);
    }

    // -- flyout -----------------------------------------------------------

    /// Show the tray flyout anchored to the bottom-right of the work area
    /// (just above the taskbar, near the tray icons). `work_right` and
    /// `work_bottom` arrive from the tray thread in physical pixels;
    /// `pixels_per_point` is the window DPI scale.
    fn open_flyout(&mut self, work_right: i32, work_bottom: i32, pixels_per_point: f32) {
        self.flyout.set_prefs(
            self.profile.lightbar_color,
            self.profile.lightbar_brightness,
        );
        let ppp = pixels_per_point.max(1.0);
        let x = (work_right as f32 / ppp - flyout::WIDTH - FLYOUT_SCREEN_MARGIN).max(0.0);
        let y = (work_bottom as f32 / ppp - flyout::HEIGHT - FLYOUT_SCREEN_MARGIN).max(0.0);
        self.flyout_pos = (x, y);
        self.flyout_open = true;
        self.flyout.set_active(self.worker.is_some());
        self.flyout.request_flyout_repaint();
    }

    pub fn close_flyout(&mut self) {
        self.flyout_open = false;
    }

    pub fn flyout_open(&self) -> bool {
        self.flyout_open
    }

    pub fn flyout_pos(&self) -> (f32, f32) {
        self.flyout_pos
    }

    pub fn flyout_bridge(&self) -> &Arc<FlyoutBridge> {
        &self.flyout
    }

    // -- tray -------------------------------------------------------------

    /// Push the On/Off state (tooltip + icon) to the tray. Only crosses the
    /// thread boundary when something actually changed.
    fn sync_tray(&mut self) {
        let state = self.shared.snapshot();
        let active = self.worker.is_some();
        let detail = if state.error.is_some() {
            "Error".to_string()
        } else if active && state.ds_connected {
            match state.battery_percent {
                Some(p) => format!(
                    "DualSense {p}%{}",
                    if state.charging == Some(true) {
                        " · Charging"
                    } else {
                        ""
                    }
                ),
                None => "Connected".to_string(),
            }
        } else if active {
            "Waiting for DualSense".to_string()
        } else {
            String::new()
        };
        let key = format!("{active}|{detail}");
        if key != self.last_tray_status {
            tray::set_status(active, detail);
            self.last_tray_status = key;
        }
    }

    fn persist_profile(&mut self, ctx: &Context) {
        self.profile.sanitize();
        self.shared.set_profile(self.profile.clone());
        self.flyout.set_prefs(
            self.profile.lightbar_color,
            self.profile.lightbar_brightness,
        );
        match config::save_profile(&self.profile) {
            Ok(()) => self.save_error = None,
            Err(e) => self.save_error = Some(e.to_string()),
        }
        if self.flyout_open {
            self.flyout.request_flyout_repaint();
        }
        ctx.request_repaint();
    }
}

// -- main window content -----------------------------------------------------

/// One compact single-row Lightbar control: label, seven preset swatches,
/// brightness slider and percentage readout. Returns `true` when changed.
fn lightbar_row(ui: &mut egui::Ui, profile: &mut Profile) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(RichText::new("Lightbar").size(13.0).color(TEXT));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for color in LightbarColor::ALL {
                let selected = profile.lightbar_color == color;
                if widgets::color_swatch(ui, color, selected)
                    .on_hover_text(color.label())
                    .clicked()
                {
                    if profile.lightbar_color != color {
                        profile.lightbar_color = color;
                        changed = true;
                    }
                }
            }
        });
        // Reserve room for the percentage readout, then give the slider all
        // remaining width so the whole control stays on one line.
        let pct_w = 36.0;
        let slider_w = (ui.available_width() - pct_w - 2.0).max(48.0);
        let mut brightness = profile.lightbar_brightness.min(100) as f32;
        if widgets::squircle_slider(ui, &mut brightness, 0.0..=100.0, slider_w) {
            let b = brightness.round().clamp(0.0, 100.0) as u8;
            if b != profile.lightbar_brightness {
                profile.lightbar_brightness = b;
                changed = true;
            }
        }
        ui.add_sized(
            [pct_w, 22.0],
            egui::Label::new(
                RichText::new(format!("{}%", profile.lightbar_brightness))
                    .size(11.0)
                    .color(MUTED),
            )
            .selectable(false),
        );
    });
    changed
}

impl App {
    /// Headless root logic: flyout requests, tray actions and tray status.
    /// Runs for every wake-up, even while the main window is minimized and
    /// nothing is painted.
    pub fn tick(&mut self, ctx: &Context, ctl: &MainCtl) {
        // 1. Requests coming from the flyout window (toggle, lightbar,
        //    Open Settings, Quit, auto-dismiss on focus loss).
        let mut settings_changed = false;
        for req in self.flyout.take_requests() {
            match req {
                FlyoutRequest::ToggleTranslation => {
                    self.toggle_translation(ctx, &ctl.waker);
                    if self.flyout_open {
                        self.flyout.request_flyout_repaint();
                    }
                }
                FlyoutRequest::ShowMain => {
                    self.close_flyout();
                    self.show_window(ctx, ctl);
                }
                FlyoutRequest::Quit => {
                    self.quit(ctx, ctl);
                    return;
                }
                FlyoutRequest::SetLightbar(prefs) => {
                    let LightbarPrefs { color, brightness } = prefs;
                    let brightness = brightness.min(100);
                    if self.profile.lightbar_color != color
                        || self.profile.lightbar_brightness != brightness
                    {
                        self.profile.lightbar_color = color;
                        self.profile.lightbar_brightness = brightness;
                        settings_changed = true;
                    }
                }
                FlyoutRequest::Dismiss => {
                    if self.flyout_open {
                        self.close_flyout();
                        self.flyout.record_dismiss();
                    }
                }
            }
        }
        // Apply and persist flyout-driven edits right away — even while the
        // main window is hidden in the tray. This also broadcasts the new
        // profile to the worker so lightbar changes reach the controller
        // immediately.
        if settings_changed {
            self.persist_profile(ctx);
        }

        // 2. Tray actions (toggle the flyout).
        let mut tray_toggle: Option<(i32, i32)> = None;
        while let Ok(action) = self.tray_rx.try_recv() {
            match action {
                TrayAction::ToggleFlyout {
                    work_right,
                    work_bottom,
                } => tray_toggle = Some((work_right, work_bottom)),
            }
        }
        if let Some((work_right, work_bottom)) = tray_toggle {
            if self.flyout_open {
                // Second click on the tray icon while open: dismiss.
                self.close_flyout();
            } else if !self.flyout.dismissed_recently() {
                // The dismiss-on-focus-loss from *this* click may already
                // have run; don't immediately reopen in that case.
                self.open_flyout(work_right, work_bottom, ctl.window.scale_factor() as f32);
            }
        }

        // Keep the tray tooltip / icon in sync with On/Off state even when
        // the window is hidden or minimized.
        self.sync_tray();
    }

    /// Paint the main window (only called while it is visible on screen).
    pub fn ui(&mut self, ctx: &Context, ctl: &MainCtl) {
        let state = self.shared.snapshot();
        let translating = self.worker.is_some();
        let mut settings_changed = false;

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(BG)
                    .inner_margin(Margin::symmetric(16.0, 12.0)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // -- Status card (first element; no in-window header) --
                        widgets::card(ui, |ui| {
                            if state.ds_connected {
                                widgets::status_line(ui, GREEN, "DualSense", &state.ds_label);
                                if let Some(pct) = state.battery_percent {
                                    ui.add_space(2.0);
                                    ui.horizontal(|ui| {
                                        ui.add_space(2.0);
                                        ui.label(RichText::new("Battery").size(12.0).color(MUTED));
                                        ui.add_space(4.0);
                                        let charging = state.charging == Some(true);
                                        widgets::battery_bar(
                                            ui,
                                            pct,
                                            if charging { GREEN } else { ACCENT },
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{pct}%{}",
                                                        if charging { " · Charging" } else { "" }
                                                    ))
                                                    .size(11.5)
                                                    .color(MUTED),
                                                );
                                            },
                                        );
                                    });
                                }
                            } else {
                                widgets::status_line(ui, FAINT, "DualSense", "Not connected");
                            }

                            ui.add_space(2.0);

                            let (dot, detail) = if translating && state.error.is_some() {
                                (RED, "Error")
                            } else if translating && state.vigem_ready {
                                (GREEN, "Ready")
                            } else if translating {
                                (ORANGE, "Starting…")
                            } else {
                                (FAINT, "Stopped")
                            };
                            widgets::status_line(ui, dot, "Virtual XInput", detail);

                            if let Some(err) = &state.error {
                                ui.add_space(8.0);
                                widgets::error_banner(ui, err);
                            } else if !translating {
                                if let Some(driver_err) = &self.driver_error {
                                    ui.add_space(8.0);
                                    widgets::error_banner(ui, driver_err);
                                }
                            }
                            if let Some(save_err) = &self.save_error {
                                ui.add_space(8.0);
                                widgets::error_banner(
                                    ui,
                                    &format!("Could not save settings: {save_err}"),
                                );
                            }

                            ui.add_space(8.0);

                            // Prominent Start / Stop translation button.
                            let (label, fill, hover_fill, stroke, text_color) = if translating {
                                (
                                    "Stop Translation",
                                    Color32::from_rgb(45, 45, 50),
                                    Color32::from_rgb(58, 58, 64),
                                    Stroke::new(1.0_f32, Color32::from_rgb(64, 64, 70)),
                                    Color32::from_rgb(255, 128, 120),
                                )
                            } else {
                                (
                                    "Start Translation",
                                    ACCENT,
                                    Color32::from_rgb(28, 148, 255),
                                    Stroke::NONE,
                                    Color32::WHITE,
                                )
                            };
                            if widgets::squircle_button(
                                ui,
                                egui::vec2(ui.available_width(), 36.0),
                                label,
                                14.0,
                                10.0,
                                fill,
                                hover_fill,
                                stroke,
                                text_color,
                            )
                            .clicked()
                            {
                                self.toggle_translation(ctx, &ctl.waker);
                            }
                        });

                        ui.add_space(8.0);

                        // -- Settings card ------------------------------------
                        widgets::card(ui, |ui| {
                            ui.label(RichText::new("Settings").size(12.0).strong().color(FAINT));
                            ui.add_space(3.0);

                            // Profile preset picker.
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Profile").size(13.0).color(TEXT));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let names: Vec<&str> =
                                        self.presets.iter().map(|p| p.name.as_str()).collect();
                                    let selected = self
                                        .presets
                                        .iter()
                                        .position(|p| p.name == self.profile.name);
                                    let mut open = self.profile_open;
                                    let chosen = widgets::squircle_select(
                                        ui,
                                        "profile_preset",
                                        168.0,
                                        &self.profile.name,
                                        &mut open,
                                        &names,
                                        selected,
                                    );
                                    let closed_by_choice = chosen.is_some();
                                    if let Some(idx) = chosen {
                                        // Presets shape mapping only; keep the
                                        // user's lightbar color/brightness.
                                        let color = self.profile.lightbar_color;
                                        let brightness = self.profile.lightbar_brightness;
                                        self.profile = self.presets[idx].clone();
                                        self.profile.lightbar_color = color;
                                        self.profile.lightbar_brightness = brightness;
                                        settings_changed = true;
                                    }
                                    self.profile_open = open && !closed_by_choice;
                                });
                            });

                            ui.add_space(4.0);

                            settings_changed |= widgets::slider_row(
                                ui,
                                "Left stick deadzone",
                                &mut self.profile.left_deadzone,
                                0.0..=0.35,
                                2,
                            );
                            ui.add_space(2.0);
                            settings_changed |= widgets::slider_row(
                                ui,
                                "Right stick deadzone",
                                &mut self.profile.right_deadzone,
                                0.0..=0.35,
                                2,
                            );
                            ui.add_space(2.0);
                            settings_changed |= widgets::slider_row(
                                ui,
                                "Trigger threshold",
                                &mut self.profile.trigger_threshold,
                                0.0..=0.60,
                                2,
                            );
                            ui.add_space(4.0);

                            // Trigger curve picker.
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Trigger curve").size(13.0).color(TEXT));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let names: Vec<&str> =
                                        TriggerCurve::ALL.iter().map(|c| c.label()).collect();
                                    let selected = TriggerCurve::ALL
                                        .iter()
                                        .position(|c| *c == self.profile.trigger_curve);
                                    let mut open = self.curve_open;
                                    let chosen = widgets::squircle_select(
                                        ui,
                                        "trigger_curve",
                                        168.0,
                                        self.profile.trigger_curve.label(),
                                        &mut open,
                                        &names,
                                        selected,
                                    );
                                    let closed_by_choice = chosen.is_some();
                                    if let Some(idx) = chosen {
                                        self.profile.trigger_curve = TriggerCurve::ALL[idx];
                                        settings_changed = true;
                                    }
                                    self.curve_open = open && !closed_by_choice;
                                });
                            });

                            ui.add_space(4.0);

                            // Lightbar color presets + brightness, single row.
                            settings_changed |= lightbar_row(ui, &mut self.profile);
                        });

                        ui.add_space(8.0);

                        // -- Quiet footer actions -----------------------------
                        ui.horizontal(|ui| {
                            if widgets::text_button(ui, "Minimize to Tray", 12.5, MUTED).clicked() {
                                self.hide_to_tray(ctl);
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if widgets::text_button(ui, "Quit", 12.5, MUTED).clicked() {
                                    self.quit(ctx, ctl);
                                }
                            });
                        });
                    });
            });

        // Persist + broadcast only on interaction frames (never per packet).
        if settings_changed {
            self.persist_profile(ctx);
        }
        // Keep the flyout's local copy of the lightbar prefs in sync and let
        // it repaint immediately when it is open alongside these edits.
        self.flyout.set_prefs(
            self.profile.lightbar_color,
            self.profile.lightbar_brightness,
        );

        // Reflect a Start/Stop click (or worker state change) in the tray
        // right away instead of waiting for the next tick.
        self.sync_tray();
    }
}

/// Procedural 64×64 window icon (gamepad silhouette) — no bundled asset.
pub fn window_icon() -> Option<Icon> {
    let (w, h) = (64u32, 64u32);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    let inside = |x: i32, y: i32| {
        let (x0, x1, y0, y1, r) = (6, 57, 22, 45, 9);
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
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let (r, g, b, a): (u8, u8, u8, u8) = if disc(x, y, 22, 34, 6) || disc(x, y, 42, 36, 6) {
                (150, 160, 175, 255)
            } else if (x >= 13 && x <= 17 && y >= 27 && y <= 39)
                || (x >= 9 && x <= 21 && y >= 31 && y <= 35)
            {
                (90, 200, 250, 255)
            } else if disc(x, y, 48, 28, 4)
                || disc(x, y, 53, 34, 4)
                || disc(x, y, 43, 34, 4)
                || disc(x, y, 48, 40, 4)
            {
                (250, 90, 110, 255)
            } else if inside(x, y) {
                (38, 44, 54, 255)
            } else {
                (0, 0, 0, 0)
            };
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            rgba[i] = r;
            rgba[i + 1] = g;
            rgba[i + 2] = b;
            rgba[i + 3] = a;
        }
    }
    Icon::from_rgba(rgba, w, h).ok()
}
