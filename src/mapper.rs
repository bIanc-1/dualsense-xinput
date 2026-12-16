//! Input mapping: a [`Profile`] turns a parsed DualSense state into an
//! Xbox 360 report. Pure functions only — unit-tested, no I/O, no allocation
//! on the hot path.

use serde::{Deserialize, Serialize};

use crate::ds5::DsState;
use crate::vigem::{self, Xbox360Report};

// ---------------------------------------------------------------------------
// Enums used both as settings and as TOML values.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TriggerCurve {
    Linear,
    Quadratic,
    Cubic,
}

impl TriggerCurve {
    pub fn exponent(self) -> f32 {
        match self {
            Self::Linear => 1.0,
            Self::Quadratic => 2.0,
            Self::Cubic => 3.0,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::Quadratic => "Quadratic",
            Self::Cubic => "Cubic",
        }
    }
    pub const ALL: [Self; 3] = [Self::Linear, Self::Quadratic, Self::Cubic];
}

/// Lightbar color presets. `Off` turns the lightbar fully dark; the remaining
/// colors are scaled by the profile's brightness percentage when sent to the
/// controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LightbarColor {
    Off,
    White,
    Blue,
    Red,
    Green,
    Purple,
    Orange,
}

impl Default for LightbarColor {
    fn default() -> Self {
        Self::Blue
    }
}

impl LightbarColor {
    pub const ALL: [Self; 7] = [
        Self::Off,
        Self::White,
        Self::Blue,
        Self::Red,
        Self::Green,
        Self::Purple,
        Self::Orange,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::White => "White",
            Self::Blue => "Blue",
            Self::Red => "Red",
            Self::Green => "Green",
            Self::Purple => "Purple",
            Self::Orange => "Orange",
        }
    }

    /// Full-brightness RGB value (before applying the brightness percentage).
    /// `Off` is all zeroes.
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Self::Off => [0, 0, 0],
            Self::White => [255, 255, 255],
            Self::Blue => [10, 132, 255],
            Self::Red => [255, 69, 58],
            Self::Green => [48, 209, 88],
            Self::Purple => [191, 90, 242],
            Self::Orange => [255, 159, 10],
        }
    }
}

/// An Xbox-facing action a physical DualSense button can be remapped to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum XboxAction {
    None,
    A,
    B,
    X,
    Y,
    Lb,
    Rb,
    Lt,
    Rt,
    Ls,
    Rs,
    Back,
    Start,
    Guide,
}

// Remapping UI is intentionally not shown any more; the action table and
// labels stay available for the config schema / future profiles.
#[allow(dead_code)]
impl XboxAction {
    pub const ALL: [Self; 14] = [
        Self::None,
        Self::A,
        Self::B,
        Self::X,
        Self::Y,
        Self::Lb,
        Self::Rb,
        Self::Lt,
        Self::Rt,
        Self::Ls,
        Self::Rs,
        Self::Back,
        Self::Start,
        Self::Guide,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::A => "A / Cross",
            Self::B => "B / Circle",
            Self::X => "X / Square",
            Self::Y => "Y / Triangle",
            Self::Lb => "LB",
            Self::Rb => "RB",
            Self::Lt => "LT (digital)",
            Self::Rt => "RT (digital)",
            Self::Ls => "Left stick click",
            Self::Rs => "Right stick click",
            Self::Back => "View / Back",
            Self::Start => "Menu / Start",
            Self::Guide => "Guide / PS",
        }
    }

    /// Button bit for non-trigger actions (`None`/`Lt`/`Rt` return 0).
    fn bit(self) -> u16 {
        match self {
            Self::A => vigem::BTN_A,
            Self::B => vigem::BTN_B,
            Self::X => vigem::BTN_X,
            Self::Y => vigem::BTN_Y,
            Self::Lb => vigem::BTN_LEFT_SHOULDER,
            Self::Rb => vigem::BTN_RIGHT_SHOULDER,
            Self::Ls => vigem::BTN_LEFT_THUMB,
            Self::Rs => vigem::BTN_RIGHT_THUMB,
            Self::Back => vigem::BTN_BACK,
            Self::Start => vigem::BTN_START,
            Self::Guide => vigem::BTN_GUIDE,
            Self::None | Self::Lt | Self::Rt => 0,
        }
    }
}

// ---------------------------------------------------------------------------
// Profile
// ---------------------------------------------------------------------------

fn default_dz() -> f32 {
    0.12
}
/// No trigger deadzone by default: light touches register immediately and
/// the analog value is passed through 1:1 (DSX-style natural triggers).
fn default_trigger_threshold() -> f32 {
    0.0
}
fn act_a() -> XboxAction {
    XboxAction::A
}
fn act_b() -> XboxAction {
    XboxAction::B
}
fn act_x() -> XboxAction {
    XboxAction::X
}
fn act_y() -> XboxAction {
    XboxAction::Y
}
fn act_lb() -> XboxAction {
    XboxAction::Lb
}
fn act_rb() -> XboxAction {
    XboxAction::Rb
}
fn act_ls() -> XboxAction {
    XboxAction::Ls
}
fn act_rs() -> XboxAction {
    XboxAction::Rs
}
fn act_back() -> XboxAction {
    XboxAction::Back
}
fn act_start() -> XboxAction {
    XboxAction::Start
}
fn act_guide() -> XboxAction {
    XboxAction::Guide
}
fn default_lightbar_brightness() -> u8 {
    100
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default = "default_profile_name")]
    pub name: String,
    #[serde(default = "default_dz")]
    pub left_deadzone: f32,
    #[serde(default = "default_dz")]
    pub right_deadzone: f32,
    #[serde(default = "default_trigger_threshold")]
    pub trigger_threshold: f32,
    #[serde(default)]
    pub trigger_curve: TriggerCurve,
    #[serde(default)]
    pub swap_sticks: bool,
    #[serde(default)]
    pub invert_right_y: bool,
    /// DualSense lightbar color preset.
    #[serde(default)]
    pub lightbar_color: LightbarColor,
    /// DualSense lightbar brightness (0..=100%). Applied by scaling the RGB
    /// values sent in the HID output report.
    #[serde(default = "default_lightbar_brightness")]
    pub lightbar_brightness: u8,
    // Remappable buttons.
    #[serde(default = "act_a")]
    pub cross: XboxAction,
    #[serde(default = "act_b")]
    pub circle: XboxAction,
    #[serde(default = "act_x")]
    pub square: XboxAction,
    #[serde(default = "act_y")]
    pub triangle: XboxAction,
    #[serde(default = "act_lb")]
    pub l1: XboxAction,
    #[serde(default = "act_rb")]
    pub r1: XboxAction,
    #[serde(default = "act_ls")]
    pub l3: XboxAction,
    #[serde(default = "act_rs")]
    pub r3: XboxAction,
    #[serde(default = "act_back")]
    pub create: XboxAction,
    #[serde(default = "act_start")]
    pub options: XboxAction,
    #[serde(default = "act_guide")]
    pub ps: XboxAction,
    #[serde(default)]
    pub touchpad: XboxAction,
}

fn default_profile_name() -> String {
    "Default".to_string()
}

impl Default for TriggerCurve {
    fn default() -> Self {
        Self::Linear
    }
}

impl Default for XboxAction {
    fn default() -> Self {
        Self::None
    }
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: default_profile_name(),
            left_deadzone: default_dz(),
            right_deadzone: default_dz(),
            trigger_threshold: default_trigger_threshold(),
            trigger_curve: TriggerCurve::Linear,
            swap_sticks: false,
            invert_right_y: false,
            lightbar_color: LightbarColor::default(),
            lightbar_brightness: default_lightbar_brightness(),
            cross: act_a(),
            circle: act_b(),
            square: act_x(),
            triangle: act_y(),
            l1: act_lb(),
            r1: act_rb(),
            l3: act_ls(),
            r3: act_rs(),
            create: act_back(),
            options: act_start(),
            ps: act_guide(),
            touchpad: XboxAction::None,
        }
    }
}

impl Profile {
    /// Clamp numeric fields into sane ranges (e.g. after loading TOML).
    pub fn sanitize(&mut self) {
        self.left_deadzone = self.left_deadzone.clamp(0.0, 0.35);
        self.right_deadzone = self.right_deadzone.clamp(0.0, 0.35);
        self.trigger_threshold = self.trigger_threshold.clamp(0.0, 0.60);
        self.lightbar_brightness = self.lightbar_brightness.min(100);
        if self.name.trim().is_empty() {
            self.name = "Custom".to_string();
        }
    }

    /// Final RGB values to send for the lightbar: selected color scaled by the
    /// brightness percentage (`Off` / 0% -> `[0, 0, 0]`).
    pub fn lightbar_output_rgb(&self) -> [u8; 3] {
        if matches!(self.lightbar_color, LightbarColor::Off) {
            return [0, 0, 0];
        }
        let rgb = self.lightbar_color.rgb();
        let brightness = self.lightbar_brightness.min(100) as u32;
        let scale = |c: u8| ((c as u32 * brightness + 50) / 100).min(255) as u8;
        [scale(rgb[0]), scale(rgb[1]), scale(rgb[2])]
    }

    fn preset(name: &str, dz: f32, threshold: f32, curve: TriggerCurve, swap: bool) -> Self {
        let mut p = Self::default();
        p.name = name.to_string();
        p.left_deadzone = dz;
        p.right_deadzone = dz;
        p.trigger_threshold = threshold;
        p.trigger_curve = curve;
        p.swap_sticks = swap;
        p
    }

    /// Built-in presets offered in the profile switcher. Picking one copies
    /// it into the editable profile (and persists it) — no separate
    /// "active profile" indirection to keep in sync.
    pub fn presets() -> Vec<Profile> {
        vec![
            // Default: natural 1:1 analog triggers (threshold 0, linear).
            Self::default(),
            // Stick-only precision preset keeps the natural trigger mapping.
            Self::preset("Precision", 0.06, 0.0, TriggerCurve::Linear, false),
            // Deliberately shaped triggers (optional, not the default).
            Self::preset("Relaxed", 0.20, 0.12, TriggerCurve::Cubic, false),
            // Left-handed layout keeps the natural trigger mapping.
            Self::preset("Left-hand", 0.12, 0.0, TriggerCurve::Linear, true),
        ]
    }
}

// ---------------------------------------------------------------------------
// Mapping math
// ---------------------------------------------------------------------------

fn norm_axis(raw: u8) -> f32 {
    // Centre is 127.5, so both extremes map to exactly ±1.0 and the true
    // resting values (127/128) land within ±0.004 — well inside any
    // sane deadzone.
    ((raw as f32 - 127.5) / 127.5).clamp(-1.0, 1.0)
}

/// Radial deadzone with rescaling: sticks inside the circle report 0,
/// outside they ramp smoothly from 0 to full deflection (no snap, no
/// clipped diagonals).
fn map_stick(x_raw: u8, y_raw: u8, deadzone: f32, flip_y: bool) -> (i16, i16) {
    let x = norm_axis(x_raw);
    let mut y = norm_axis(y_raw);
    if flip_y {
        // DualSense Y grows downward; Xbox Y grows upward.
        y = -y;
    }
    let mag = x.hypot(y);
    if mag < deadzone || mag == 0.0 {
        return (0, 0);
    }
    let scaled = ((mag - deadzone) / (1.0 - deadzone)).min(1.0);
    let f = scaled / mag;
    let to_i16 = |v: f32| (v * 32767.0).round().clamp(-32767.0, 32767.0) as i16;
    (to_i16(x * f), to_i16(y * f))
}

/// Map one analog trigger pressure (0..=255 from the DualSense report) to
/// the Xbox 360 trigger value (0..=255).
///
/// With the default settings (threshold `0.0`, linear curve) this is an exact
/// 1:1 pass-through of the 8-bit analog value — no deadzone, no rescaling,
/// no snapping of partial pulls to 0 or 255 — matching DSX's default natural
/// trigger behaviour. The digital click bit (`l2_btn`/`r2_btn`) is not used
/// here: it only flips at the end of travel and the analog byte is the
/// authoritative pressure, so a partial pull is never forced to 255.
///
/// A non-zero threshold or a non-linear curve (optional user settings)
/// reshapes the response: values at/below the threshold become 0 and the
/// remainder is rescaled through the curve.
fn map_trigger(analog: u8, threshold: f32, curve: TriggerCurve) -> u8 {
    if threshold <= 0.0 && matches!(curve, TriggerCurve::Linear) {
        return analog;
    }
    let a = analog as f32 / 255.0;
    if a <= threshold {
        return 0;
    }
    let t = ((a - threshold) / (1.0 - threshold).max(f32::EPSILON)).clamp(0.0, 1.0);
    (t.powf(curve.exponent()) * 255.0).round() as u8
}

fn dpad_bits(hat: u8) -> u16 {
    match hat {
        0 => vigem::BTN_DPAD_UP,
        1 => vigem::BTN_DPAD_UP | vigem::BTN_DPAD_RIGHT,
        2 => vigem::BTN_DPAD_RIGHT,
        3 => vigem::BTN_DPAD_DOWN | vigem::BTN_DPAD_RIGHT,
        4 => vigem::BTN_DPAD_DOWN,
        5 => vigem::BTN_DPAD_DOWN | vigem::BTN_DPAD_LEFT,
        6 => vigem::BTN_DPAD_LEFT,
        7 => vigem::BTN_DPAD_UP | vigem::BTN_DPAD_LEFT,
        _ => 0,
    }
}

fn apply_action(report: &mut Xbox360Report, action: XboxAction, pressed: bool) {
    if !pressed {
        return;
    }
    match action {
        XboxAction::Lt => report.left_trigger = 255,
        XboxAction::Rt => report.right_trigger = 255,
        _ => report.buttons |= action.bit(),
    }
}

/// Full translation of one DualSense state. Allocation-free.
pub fn map(profile: &Profile, ds: &DsState) -> Xbox360Report {
    let (lx, ly, l_click) = if profile.swap_sticks {
        (ds.rx, ds.ry, ds.r3)
    } else {
        (ds.lx, ds.ly, ds.l3)
    };
    let (rx, ry, r_click) = if profile.swap_sticks {
        (ds.lx, ds.ly, ds.l3)
    } else {
        (ds.rx, ds.ry, ds.r3)
    };

    let (thumb_lx, thumb_ly) = map_stick(lx, ly, profile.left_deadzone, true);
    let (thumb_rx, thumb_ry) = map_stick(rx, ry, profile.right_deadzone, !profile.invert_right_y);

    let mut report = Xbox360Report {
        buttons: dpad_bits(ds.dpad),
        left_trigger: map_trigger(ds.l2, profile.trigger_threshold, profile.trigger_curve),
        right_trigger: map_trigger(ds.r2, profile.trigger_threshold, profile.trigger_curve),
        thumb_lx,
        thumb_ly,
        thumb_rx,
        thumb_ry,
    };

    // Remappable buttons (digital LT/RT targets intentionally override the
    // analog value computed above with "fully pressed").
    for (pressed, action) in [
        (ds.cross, profile.cross),
        (ds.circle, profile.circle),
        (ds.square, profile.square),
        (ds.triangle, profile.triangle),
        (ds.l1, profile.l1),
        (ds.r1, profile.r1),
        (l_click, profile.l3),
        (r_click, profile.r3),
        (ds.create, profile.create),
        (ds.options, profile.options),
        (ds.ps, profile.ps),
        (ds.touchpad, profile.touchpad),
    ] {
        apply_action(&mut report, action, pressed);
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn centred() -> DsState {
        DsState::neutral()
    }

    #[test]
    fn centred_sticks_are_zero_after_deadzone() {
        let r = map(&Profile::default(), &centred());
        assert_eq!(
            (r.thumb_lx, r.thumb_ly, r.thumb_rx, r.thumb_ry),
            (0, 0, 0, 0)
        );
        assert_eq!(r.buttons, 0);
        assert_eq!((r.left_trigger, r.right_trigger), (0, 0));
    }

    #[test]
    fn small_deflection_inside_deadzone_is_zero_and_full_deflection_is_full() {
        let p = Profile::default(); // dz 0.12
        let mut ds = centred();
        ds.lx = 128 + 10; // ~0.08 < 0.12
        assert_eq!(map(&p, &ds).thumb_lx, 0);
        ds.lx = 255;
        assert_eq!(map(&p, &ds).thumb_lx, 32767);
        ds.lx = 128; // re-centre X so Y is tested on its own axis
        ds.ly = 0; // stick fully up -> Xbox +Y
        assert_eq!(map(&p, &ds).thumb_ly, 32767);
    }

    #[test]
    fn face_buttons_follow_default_mapping() {
        let p = Profile::default();
        let mut ds = centred();
        ds.cross = true;
        ds.triangle = true;
        ds.options = true;
        let r = map(&p, &ds);
        assert_eq!(r.buttons, vigem::BTN_A | vigem::BTN_Y | vigem::BTN_START);
    }

    #[test]
    fn remapping_is_honoured() {
        let mut p = Profile::default();
        p.cross = XboxAction::B;
        p.ps = XboxAction::None;
        let mut ds = centred();
        ds.cross = true;
        ds.ps = true;
        assert_eq!(map(&p, &ds).buttons, vigem::BTN_B);
    }

    #[test]
    fn dpad_diagonals_expand() {
        let p = Profile::default();
        let mut ds = centred();
        ds.dpad = 3; // down-right
        assert_eq!(
            map(&p, &ds).buttons,
            vigem::BTN_DPAD_DOWN | vigem::BTN_DPAD_RIGHT
        );
        ds.dpad = 8; // neutral
        assert_eq!(map(&p, &ds).buttons, 0);
    }

    #[test]
    fn default_triggers_are_natural_1_to_1_analog() {
        let p = Profile::default();
        assert_eq!(p.trigger_threshold, 0.0);
        assert_eq!(p.trigger_curve, TriggerCurve::Linear);

        // Every intermediate pressure, including the lightest touch (1), is
        // passed through to the virtual Xbox 360 trigger exactly unchanged.
        for v in [0u8, 1, 2, 5, 13, 32, 64, 100, 128, 137, 200, 254, 255] {
            let mut ds = centred();
            ds.l2 = v;
            ds.r2 = 255 - v;
            let r = map(&p, &ds);
            assert_eq!(r.left_trigger, v, "L2 {v} should map 1:1");
            assert_eq!(r.right_trigger, 255 - v, "R2 {} should map 1:1", 255 - v);
        }
    }

    #[test]
    fn digital_click_bit_does_not_snap_partial_pull_to_full() {
        let p = Profile::default();
        let mut ds = centred();
        ds.l2 = 100;
        ds.l2_btn = true; // click bit asserted while analog is still partial
        ds.r2 = 0;
        ds.r2_btn = true; // analog is the authoritative pressure
        let r = map(&p, &ds);
        assert_eq!(r.left_trigger, 100);
        assert_eq!(r.right_trigger, 0);
    }

    #[test]
    fn optional_threshold_and_curve_still_reshape_triggers() {
        let mut p = Profile::default();
        p.trigger_threshold = 0.12; // ~31/255: anything at/below is clipped
        let mut ds = centred();
        ds.l2 = 30;
        assert_eq!(map(&p, &ds).left_trigger, 0);
        ds.l2 = 255;
        assert_eq!(map(&p, &ds).left_trigger, 255);

        let mut p2 = Profile::default();
        p2.trigger_curve = TriggerCurve::Quadratic;
        ds.l2 = 128; // t~0.5 -> ~0.25
        let v = map(&p2, &ds).left_trigger;
        assert!((63..=65).contains(&v), "expected ~64, got {v}");
    }

    #[test]
    fn swap_sticks_and_invert_right_y() {
        let mut p = Profile::default();
        p.swap_sticks = true;
        let mut ds = centred();
        ds.rx = 255; // right stick raw feeds the virtual left stick when swapped
        assert_eq!(map(&p, &ds).thumb_lx, 32767);
        assert_eq!(map(&p, &ds).thumb_rx, 0);

        let mut p2 = Profile::default();
        p2.invert_right_y = true;
        let mut ds2 = centred();
        ds2.ry = 0; // pushed up; inverted -> Xbox -Y
        assert_eq!(map(&p2, &ds2).thumb_ry, -32767);
    }

    #[test]
    fn lightbar_color_and_brightness_produce_scaled_rgb() {
        let mut p = Profile::default();
        assert_eq!(p.lightbar_color, LightbarColor::Blue);
        assert_eq!(p.lightbar_brightness, 100);
        assert_eq!(p.lightbar_output_rgb(), LightbarColor::Blue.rgb());

        p.lightbar_color = LightbarColor::White;
        p.lightbar_brightness = 50;
        assert_eq!(p.lightbar_output_rgb(), [128, 128, 128]);

        p.lightbar_brightness = 0;
        assert_eq!(p.lightbar_output_rgb(), [0, 0, 0]);

        p.lightbar_color = LightbarColor::Red;
        p.lightbar_brightness = 100;
        p.lightbar_color = LightbarColor::Off;
        assert_eq!(p.lightbar_output_rgb(), [0, 0, 0]);

        // Sanitising clamps an out-of-range brightness from a hand-edited file.
        p.lightbar_brightness = 250;
        p.sanitize();
        assert_eq!(p.lightbar_brightness, 100);
    }

    #[test]
    fn lightbar_settings_survive_toml_round_trip_and_old_files_default() {
        let mut p = Profile::default();
        p.lightbar_color = LightbarColor::Purple;
        p.lightbar_brightness = 42;
        let text = toml::to_string(&p).unwrap();
        let back: Profile = toml::from_str(&text).unwrap();
        assert_eq!(back.lightbar_color, LightbarColor::Purple);
        assert_eq!(back.lightbar_brightness, 42);

        // An older profile.toml without the new fields loads with defaults.
        let mut old: toml::Value = toml::from_str(&text).unwrap();
        old.as_table_mut().unwrap().remove("lightbar_color");
        old.as_table_mut().unwrap().remove("lightbar_brightness");
        let migrated: Profile = old.try_into().unwrap();
        assert_eq!(migrated.lightbar_color, LightbarColor::Blue);
        assert_eq!(migrated.lightbar_brightness, 100);
    }
}
