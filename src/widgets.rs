//! Shared visual language: palette, style, G2 continuous-curvature squircle
//! shapes and the custom-painted controls used by both the main window and
//! the tray flyout.
//!
//! Every rounded surface here is drawn as a superellipse-cornered rectangle
//! (`|x/r|^n + |y/r|^n = 1` corner arcs with `n = 4`). Unlike circular-arc
//! rounding, the curvature eases to zero where each corner meets a straight
//! edge — Apple's "continuous curvature" (G2) look — with no animation or
//! extra render passes.

use std::ops::RangeInclusive;

use eframe::egui::epaint::{PathShape, PathStroke};
use eframe::egui::{
    self, Align, Color32, Context, CursorIcon, FontId, Layout, Margin, Painter, Pos2, Rect,
    Response, Rounding, Sense, Shape, Stroke, Ui, Vec2,
};

use crate::mapper::LightbarColor;

// -- Apple-inspired dark palette -------------------------------------------

/// Window background (near-black neutral).
pub const BG: Color32 = Color32::from_rgb(17, 17, 19);
/// Surface card fill.
pub const CARD: Color32 = Color32::from_rgb(28, 28, 31);
/// Subtle 1px border.
pub const CARD_BORDER: Color32 = Color32::from_rgb(46, 46, 51);
/// 1px horizontal divider.
pub const DIVIDER: Color32 = Color32::from_rgb(43, 43, 48);
/// Control / field fill.
pub const FIELD: Color32 = Color32::from_rgb(43, 43, 47);
/// Hovered field fill.
pub const FIELD_HOVER: Color32 = Color32::from_rgb(54, 54, 60);
/// Slider / unselected track fill.
pub const TRACK: Color32 = Color32::from_rgb(52, 52, 58);
/// Primary text.
pub const TEXT: Color32 = Color32::from_rgb(242, 242, 247);
/// Secondary text.
pub const MUTED: Color32 = Color32::from_rgb(152, 152, 160);
/// Tertiary / section label text.
pub const FAINT: Color32 = Color32::from_rgb(122, 122, 130);
/// System blue.
pub const ACCENT: Color32 = Color32::from_rgb(10, 132, 255);
/// System green.
pub const GREEN: Color32 = Color32::from_rgb(48, 209, 88);
/// Soft red for errors / stop action.
pub const RED: Color32 = Color32::from_rgb(255, 105, 97);
/// System orange for transitional states.
pub const ORANGE: Color32 = Color32::from_rgb(255, 159, 10);
/// Dark error banner fill.
pub const ERROR_BG: Color32 = Color32::from_rgb(52, 30, 31);

// -- G2 continuous-curvature rounded rectangles ----------------------------

/// Superellipse exponent for the corner arcs. `2.0` would be a circular arc;
/// `4.0` gives the fuller Apple-style squircle with curvature easing to zero
/// at the straight edges (G2 continuity).
const SQUIRCLE_EXPONENT: f32 = 4.0;
/// Samples per corner arc (4 corners => 32-point convex polygon).
const CORNER_SEGMENTS: usize = 8;

/// Clockwise outline of a rounded rectangle whose corners are superellipse
/// quarter-arcs (continuous curvature). `radius` is clamped to half the
/// smaller side.
pub fn squircle_points(rect: Rect, radius: f32) -> Vec<Pos2> {
    let r = radius.clamp(0.0, rect.width().min(rect.height()) * 0.5);
    if r <= 0.01 {
        return vec![
            rect.left_top(),
            rect.right_top(),
            rect.right_bottom(),
            rect.left_bottom(),
        ];
    }
    let mut pts = Vec::with_capacity(4 * CORNER_SEGMENTS);
    let exp = 2.0 / SQUIRCLE_EXPONENT;
    // Corner centers, clockwise from top-right.
    let centers = [
        Pos2::new(rect.right() - r, rect.top() + r),
        Pos2::new(rect.right() - r, rect.bottom() - r),
        Pos2::new(rect.left() + r, rect.bottom() - r),
        Pos2::new(rect.left() + r, rect.top() + r),
    ];
    for (corner, center) in centers.iter().enumerate() {
        for i in 0..CORNER_SEGMENTS {
            let t = (i as f32 / CORNER_SEGMENTS as f32) * std::f32::consts::FRAC_PI_2;
            let a = r * t.sin().powf(exp); // 0 -> r
            let b = r * t.cos().powf(exp); // r -> 0
            let offset = match corner {
                0 => Vec2::new(a, -b),  // top-right: top edge -> right edge
                1 => Vec2::new(b, a),   // bottom-right: right edge -> bottom edge
                2 => Vec2::new(-a, b),  // bottom-left: bottom edge -> left edge
                _ => Vec2::new(-b, -a), // top-left: left edge -> top edge
            };
            pts.push(*center + offset);
        }
    }
    pts
}

/// Build a filled and/or stroked squircle shape.
pub fn squircle_shape(rect: Rect, radius: f32, fill: Color32, stroke: Stroke) -> Shape {
    Shape::Path(PathShape {
        points: squircle_points(rect, radius),
        closed: true,
        fill,
        stroke: PathStroke::from(stroke),
    })
}

/// Paint a squircle directly onto `painter`.
pub fn paint_squircle(painter: &Painter, rect: Rect, radius: f32, fill: Color32, stroke: Stroke) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    painter.add(squircle_shape(rect, radius, fill, stroke));
}

// -- Theme ------------------------------------------------------------------

/// Configure a calm dark theme: neutral surfaces, rounded controls, subtle
/// borders and Apple system accent colors. Zero animation / repaint cost.
pub fn install_style(ctx: &Context) {
    let mut style = (*ctx.style()).clone();
    let mut v = egui::Visuals::dark();

    v.panel_fill = BG;
    v.window_fill = BG;
    v.extreme_bg_color = FIELD;
    v.faint_bg_color = Color32::from_rgb(34, 34, 38);
    v.window_stroke = Stroke::new(1.0_f32, CARD_BORDER);
    v.window_rounding = Rounding::same(10.0);
    v.menu_rounding = Rounding::same(8.0);
    v.window_shadow = egui::Shadow::NONE;
    v.popup_shadow = egui::Shadow::NONE;
    v.selection.bg_fill = ACCENT;
    v.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.slider_trailing_fill = true;

    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, CARD_BORDER);
    v.widgets.noninteractive.bg_fill = CARD;
    v.widgets.noninteractive.rounding = Rounding::same(8.0);

    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.inactive.bg_fill = FIELD;
    v.widgets.inactive.weak_bg_fill = FIELD;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(58, 58, 64));
    v.widgets.inactive.rounding = Rounding::same(8.0);

    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.hovered.bg_fill = FIELD_HOVER;
    v.widgets.hovered.weak_bg_fill = FIELD_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(78, 78, 86));
    v.widgets.hovered.rounding = Rounding::same(8.0);

    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.active.bg_fill = Color32::from_rgb(68, 68, 74);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(68, 68, 74);
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(92, 92, 100));
    v.widgets.active.rounding = Rounding::same(8.0);

    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.open.bg_fill = FIELD;
    v.widgets.open.weak_bg_fill = FIELD;
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    v.widgets.open.rounding = Rounding::same(8.0);

    style.visuals = v;
    style.spacing.item_spacing = egui::vec2(8.0, 3.0);
    style.spacing.button_padding = egui::vec2(10.0, 4.0);
    style.spacing.combo_width = 168.0;
    style.spacing.interact_size.y = 22.0;
    style.text_styles = [
        (egui::TextStyle::Heading, egui::FontId::proportional(19.0)),
        (egui::TextStyle::Body, egui::FontId::proportional(13.5)),
        (egui::TextStyle::Button, egui::FontId::proportional(13.5)),
        (egui::TextStyle::Small, egui::FontId::proportional(11.0)),
        (egui::TextStyle::Monospace, egui::FontId::monospace(12.0)),
    ]
    .into();
    ctx.set_style(style);
}

// -- Surfaces & small widgets ----------------------------------------------

/// Rounded surface card (squircle, 1px border, generous padding).
pub fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let bg = ui.painter().add(Shape::Noop);
    let inner = egui::Frame::none()
        .inner_margin(Margin::same(14.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    let rect = inner.response.rect;
    ui.painter().set(
        bg,
        squircle_shape(rect, 12.0, CARD, Stroke::new(1.0_f32, CARD_BORDER)),
    );
}

/// 1px horizontal divider across the available width.
pub fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, DIVIDER);
}

/// Status row: colored dot + device name + muted detail on the right.
pub fn status_line(ui: &mut Ui, dot: Color32, name: &str, detail: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 18.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 4.0, dot);
        ui.label(egui::RichText::new(name).size(13.5).strong().color(TEXT));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(
                egui::Label::new(egui::RichText::new(detail).size(11.5).color(MUTED))
                    .truncate()
                    .selectable(false),
            );
        });
    });
}

/// Sleek battery pill bar.
pub fn battery_bar(ui: &mut Ui, pct: u8, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(124.0, 6.0), Sense::hover());
    let radius = rect.height() / 2.0;
    paint_squircle(ui.painter(), rect, radius, TRACK, Stroke::NONE);
    let frac = (pct as f32 / 100.0).clamp(0.0, 1.0);
    if frac > 0.0 {
        let mut fill = rect;
        fill.set_width((rect.width() * frac).max(6.0));
        paint_squircle(ui.painter(), fill, radius, color, Stroke::NONE);
    }
}

/// Soft error banner.
pub fn error_banner(ui: &mut Ui, text: &str) {
    let bg = ui.painter().add(Shape::Noop);
    let inner = egui::Frame::none()
        .inner_margin(Margin::symmetric(10.0, 8.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new(text)
                    .size(12.0)
                    .color(Color32::from_rgb(255, 138, 130)),
            );
        });
    ui.painter().set(
        bg,
        squircle_shape(inner.response.rect, 8.0, ERROR_BG, Stroke::NONE),
    );
}

// -- Buttons ----------------------------------------------------------------

/// Custom-painted squircle button. Returns the clickable response.
#[allow(clippy::too_many_arguments)]
pub fn squircle_button(
    ui: &mut Ui,
    size: Vec2,
    label: &str,
    font_size: f32,
    radius: f32,
    fill: Color32,
    hover_fill: Color32,
    stroke: Stroke,
    text_color: Color32,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let bg = if response.hovered() { hover_fill } else { fill };
        let painter = ui.painter();
        paint_squircle(painter, rect, radius, bg, stroke);
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            FontId::proportional(font_size),
            text_color,
        );
        painter.galley(rect.center() - galley.size() / 2.0, galley, text_color);
    }
    response
}

/// Compact text-only button with a subtle squircle hover background.
pub fn text_button(ui: &mut Ui, label: &str, font_size: f32, color: Color32) -> Response {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(font_size), color);
    let size = egui::vec2(galley.size().x + 22.0, 26.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            paint_squircle(ui.painter(), rect, 8.0, FIELD, Stroke::NONE);
        }
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, color);
    }
    response
}

// -- Toggles ----------------------------------------------------------------

/// Paint an Apple-style squircle toggle switch for `rect` (e.g. 40×24).
pub fn paint_toggle(painter: &Painter, rect: Rect, on: bool) {
    let track_fill = if on {
        GREEN
    } else {
        Color32::from_rgb(58, 58, 64)
    };
    let track_stroke = if on {
        Stroke::new(1.0_f32, Color32::from_rgb(38, 170, 76))
    } else {
        Stroke::new(1.0_f32, Color32::from_rgb(74, 74, 82))
    };
    paint_squircle(
        painter,
        rect,
        rect.height() * 0.46,
        track_fill,
        track_stroke,
    );
    let knob_size = rect.height() - 5.0;
    let knob_x = if on {
        rect.right() - 2.5 - knob_size
    } else {
        rect.left() + 2.5
    };
    let knob = Rect::from_min_size(Pos2::new(knob_x, rect.top() + 2.5), Vec2::splat(knob_size));
    paint_squircle(
        painter,
        knob,
        knob_size * 0.5,
        Color32::from_rgb(250, 250, 252),
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 0, 0, 35)),
    );
}

// -- Sliders ----------------------------------------------------------------

/// Custom-painted squircle slider (track, accent fill and squircle knob).
/// `width` is the exact control width; returns true when the value changed.
pub fn squircle_slider(
    ui: &mut Ui,
    value: &mut f32,
    range: RangeInclusive<f32>,
    width: f32,
) -> bool {
    let width = width.max(40.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 22.0), Sense::click_and_drag());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let (min, max) = (*range.start(), *range.end());
    let span = (max - min).max(f32::EPSILON);
    let mut changed = false;
    if response.dragged() || response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let pad = 8.0;
            let x0 = rect.left() + pad;
            let x1 = rect.right() - pad;
            let t = ((pos.x - x0) / (x1 - x0).max(0.001)).clamp(0.0, 1.0);
            let new = min + t * span;
            if (new - *value).abs() > 1e-6 {
                *value = new;
                changed = true;
            }
        }
    }
    let t = ((*value - min) / span).clamp(0.0, 1.0);
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let track_h = 5.0;
        let track = Rect::from_min_max(
            Pos2::new(rect.left(), rect.center().y - track_h / 2.0),
            Pos2::new(rect.right(), rect.center().y + track_h / 2.0),
        );
        let r = track_h / 2.0;
        paint_squircle(
            painter,
            track,
            r,
            TRACK,
            Stroke::new(1.0_f32, Color32::from_rgb(64, 64, 71)),
        );
        let knob_cx = rect.left() + 8.0 + (rect.width() - 16.0) * t;
        if knob_cx > track.left() + 3.0 {
            let fill = Rect::from_min_max(track.min, Pos2::new(knob_cx, track.max.y));
            paint_squircle(painter, fill, r, ACCENT, Stroke::NONE);
        }
        let knob = Rect::from_center_size(Pos2::new(knob_cx, rect.center().y), Vec2::splat(16.0));
        paint_squircle(
            painter,
            knob,
            8.0,
            Color32::from_rgb(250, 250, 252),
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 0, 0, 45)),
        );
    }
    changed
}

/// Label-left, value-right slider row; returns true when changed.
pub fn slider_row(
    ui: &mut Ui,
    title: &str,
    value: &mut f32,
    range: RangeInclusive<f32>,
    decimals: usize,
) -> bool {
    let prev_spacing = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 2.0;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title).size(13.0).color(TEXT));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                egui::RichText::new(format!("{:.*}", decimals, *value))
                    .size(11.5)
                    .color(MUTED),
            );
        });
    });
    let changed = squircle_slider(ui, value, range, ui.available_width());
    ui.spacing_mut().item_spacing.y = prev_spacing;
    changed
}

// -- Dropdown / select ------------------------------------------------------

/// Squircle dropdown. `open` is toggled on click; when open a compact
/// squircle popup lists `options` and returns the chosen index.
pub fn squircle_select(
    ui: &mut Ui,
    id_salt: &str,
    width: f32,
    selected_text: &str,
    open: &mut bool,
    options: &[&str],
    selected_index: Option<usize>,
) -> Option<usize> {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 26.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let fill = if *open || response.hovered() {
            FIELD_HOVER
        } else {
            FIELD
        };
        let border = if *open {
            Stroke::new(1.0_f32, ACCENT)
        } else {
            Stroke::new(1.0_f32, Color32::from_rgb(58, 58, 64))
        };
        let painter = ui.painter();
        paint_squircle(painter, rect, 8.0, fill, border);
        let galley =
            painter.layout_no_wrap(selected_text.to_owned(), FontId::proportional(12.5), TEXT);
        painter.galley(
            Pos2::new(rect.left() + 10.0, rect.center().y - galley.size().y / 2.0),
            galley,
            TEXT,
        );
        let cx = rect.right() - 12.0;
        let cy = rect.center().y;
        let stroke = Stroke::new(1.5_f32, MUTED);
        if *open {
            painter.add(Shape::line(
                vec![
                    Pos2::new(cx - 3.5, cy + 1.8),
                    Pos2::new(cx, cy - 1.8),
                    Pos2::new(cx + 3.5, cy + 1.8),
                ],
                stroke,
            ));
        } else {
            painter.add(Shape::line(
                vec![
                    Pos2::new(cx - 3.5, cy - 1.8),
                    Pos2::new(cx, cy + 1.8),
                    Pos2::new(cx + 3.5, cy - 1.8),
                ],
                stroke,
            ));
        }
    }
    if response.clicked() {
        *open = !*open;
    }
    let mut chosen = None;
    if *open {
        let popup_id = egui::Id::new((id_salt, "popup"));
        let ctx = ui.ctx().clone();
        let pos = Pos2::new(rect.left(), rect.bottom() + 4.0);
        let area = egui::Area::new(popup_id)
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(&ctx, |ui| {
                let bg = ui.painter().add(Shape::Noop);
                let inner = egui::Frame::none()
                    .inner_margin(Margin::same(4.0))
                    .show(ui, |ui| {
                        ui.set_width(width - 8.0);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for (idx, label) in options.iter().enumerate() {
                            let (row_rect, row_resp) = ui
                                .allocate_exact_size(Vec2::new(width - 8.0, 24.0), Sense::click());
                            let row_resp = row_resp.on_hover_cursor(CursorIcon::PointingHand);
                            let is_selected = selected_index == Some(idx);
                            let row_fill = if is_selected {
                                Color32::from_rgb(52, 52, 58)
                            } else if row_resp.hovered() {
                                Color32::from_rgb(46, 46, 52)
                            } else {
                                Color32::TRANSPARENT
                            };
                            if row_fill != Color32::TRANSPARENT {
                                paint_squircle(ui.painter(), row_rect, 6.0, row_fill, Stroke::NONE);
                            }
                            let text_color = if is_selected {
                                TEXT
                            } else {
                                Color32::from_rgb(204, 204, 212)
                            };
                            let g = ui.painter().layout_no_wrap(
                                (*label).to_owned(),
                                FontId::proportional(12.5),
                                text_color,
                            );
                            ui.painter().galley(
                                Pos2::new(
                                    row_rect.left() + 8.0,
                                    row_rect.center().y - g.size().y / 2.0,
                                ),
                                g,
                                text_color,
                            );
                            if row_resp.clicked() {
                                chosen = Some(idx);
                            }
                        }
                    });
                ui.painter().set(
                    bg,
                    squircle_shape(
                        inner.response.rect,
                        10.0,
                        Color32::from_rgb(30, 30, 34),
                        Stroke::new(1.0_f32, CARD_BORDER),
                    ),
                );
            });
        let popup_rect = area.response.rect;
        let pointer_click = ctx.input(|i| i.pointer.any_click());
        let pointer_pos = ctx.input(|i| i.pointer.interact_pos());
        let clicked_outside = pointer_click
            && pointer_pos.map_or(false, |p| !popup_rect.contains(p) && !rect.contains(p));
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) || clicked_outside || chosen.is_some() {
            *open = false;
        }
    }
    chosen
}

// -- Lightbar swatches & icons ---------------------------------------------

/// Squircle color swatch for the lightbar presets. Returns the clickable
/// response (18×18 hit target with a 13×13 swatch and a selection ring).
pub fn color_swatch(ui: &mut Ui, color: LightbarColor, selected: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if selected {
            let ring = rect.shrink(0.5);
            paint_squircle(
                painter,
                ring,
                6.5,
                Color32::TRANSPARENT,
                Stroke::new(1.5_f32, TEXT),
            );
        }
        let inner = Rect::from_center_size(rect.center(), Vec2::splat(13.0));
        let is_off = color == LightbarColor::Off;
        let fill = if is_off {
            Color32::from_rgb(52, 52, 58)
        } else {
            let [r, g, b] = color.rgb();
            if response.hovered() {
                Color32::from_rgb(
                    r.saturating_add(18),
                    g.saturating_add(18),
                    b.saturating_add(18),
                )
            } else {
                Color32::from_rgb(r, g, b)
            }
        };
        let stroke = if is_off {
            Stroke::new(1.0_f32, CARD_BORDER)
        } else if matches!(color, LightbarColor::White) {
            Stroke::new(1.0_f32, Color32::from_rgb(96, 96, 104))
        } else {
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 36))
        };
        paint_squircle(painter, inner, 4.5, fill, stroke);
        if is_off {
            let s = Stroke::new(1.4_f32, MUTED);
            painter.line_segment(
                [
                    Pos2::new(inner.left() + 4.0, inner.bottom() - 4.0),
                    Pos2::new(inner.right() - 4.0, inner.top() + 4.0),
                ],
                s,
            );
        }
    }
    response
}

/// Small battery glyph with fill level. `rect` is about 20×10.
pub fn paint_battery(painter: &Painter, rect: Rect, pct: Option<u8>, charging: bool) {
    let body = Rect::from_min_max(rect.min, Pos2::new(rect.right() - 3.0, rect.bottom()));
    let nub = Rect::from_min_size(
        Pos2::new(body.right() + 0.5, rect.center().y - 2.0),
        Vec2::new(2.0, 4.0),
    );
    paint_squircle(
        painter,
        body,
        2.5,
        Color32::TRANSPARENT,
        Stroke::new(1.0_f32, MUTED),
    );
    paint_squircle(painter, nub, 1.0, MUTED, Stroke::NONE);
    if let Some(p) = pct {
        let inset = 2.0;
        let max_w = body.width() - inset * 2.0;
        let w = max_w * (p.min(100) as f32 / 100.0);
        if w > 0.5 {
            let fill = Rect::from_min_size(
                Pos2::new(body.left() + inset, body.top() + inset),
                Vec2::new(w.max(1.5), body.height() - inset * 2.0),
            );
            let color = if charging {
                GREEN
            } else if p <= 20 {
                RED
            } else {
                TEXT
            };
            paint_squircle(painter, fill, 1.5, color, Stroke::NONE);
        }
    }
}

/// Connection glyph: a little USB plug or the Bluetooth rune, drawn as
/// vector strokes inside `rect` (about 14×14). `mode` is "USB", "BLUETOOTH" or
/// something else (draws a simple link dot).
pub fn paint_connection_icon(painter: &Painter, rect: Rect, mode: &str, color: Color32) {
    let c = rect.center();
    let stroke = Stroke::new(1.25_f32, color);
    match mode {
        "BLUETOOTH" => {
            let top = rect.top() + 1.0;
            let bot = rect.bottom() - 1.0;
            let w = 3.4;
            painter.line_segment([Pos2::new(c.x, top), Pos2::new(c.x, bot)], stroke);
            painter.add(Shape::line(
                vec![
                    Pos2::new(c.x - w, top + 2.6),
                    Pos2::new(c.x + w, c.y),
                    Pos2::new(c.x - w, bot - 2.6),
                ],
                stroke,
            ));
            painter.add(Shape::line(
                vec![
                    Pos2::new(c.x + w, top + 2.6),
                    Pos2::new(c.x - w, c.y),
                    Pos2::new(c.x + w, bot - 2.6),
                ],
                stroke,
            ));
        }
        "USB" => {
            let body = Rect::from_center_size(Pos2::new(c.x, c.y + 1.8), Vec2::new(8.0, 6.0));
            paint_squircle(
                painter,
                body,
                2.0,
                Color32::TRANSPARENT,
                Stroke::new(1.2_f32, color),
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - 2.0, body.top() + 0.5),
                    Pos2::new(c.x - 2.0, rect.top() + 0.8),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + 2.0, body.top() + 0.5),
                    Pos2::new(c.x + 2.0, rect.top() + 0.8),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x, body.bottom()),
                    Pos2::new(c.x, rect.bottom() - 0.5),
                ],
                stroke,
            );
        }
        _ => {
            painter.circle_filled(c, 2.5, color);
        }
    }
}

/// Small right-pointing chevron (e.g. "Open Settings" affordance).
pub fn paint_chevron_right(painter: &Painter, center: Pos2, color: Color32) {
    let s = Stroke::new(1.5_f32, color);
    painter.add(Shape::line(
        vec![
            Pos2::new(center.x - 2.0, center.y - 4.0),
            Pos2::new(center.x + 2.0, center.y),
            Pos2::new(center.x - 2.0, center.y + 4.0),
        ],
        s,
    ));
}
