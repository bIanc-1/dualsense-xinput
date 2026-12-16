//! DualSense HID input-report parsing.
//!
//! Layouts follow the kernel `hid-playstation` driver (`dualsense_input_report`):
//! a common payload preceded by a transport-specific header.
//!
//! * USB:        report `0x01`, 64 bytes, common payload starts at byte 1.
//! * Bluetooth:  report `0x31`, 78 bytes, common payload starts at byte 2
//!               (last 4 bytes are a CRC32 we do not need for input).
//! * Bluetooth minimal report `0x01` (short) is also accepted: the first
//!   bytes share the common layout, it just has no motion/battery tail.
//!
//! Common payload offsets:
//! ```text
//!  0 lx   1 ly   2 rx   3 ry   4 l2   5 r2   6 seq
//!  7 buttons0  8 buttons1  9 buttons2  10 buttons3
//! 52 status0 (battery) ...
//! ```
//! `l2` and `r2` are the true 8-bit analog trigger pressures (0 = released,
//! 255 = fully pressed); the same layout applies to USB and Bluetooth
//! (the only difference is the header length before the common payload).
//! `buttons0`: low nibble = D-pad hat (0=up,1=up-right,2=right,3=down-right,
//! 4=down,5=down-left,6=left,7=up-left,8=neutral), then Square/Cross/Circle/Triangle.
//! `buttons1`: L1 R1 L2 R2 Create Options L3 R3.
//! `buttons2`: PS, touchpad click, mic mute, (Edge: FN/paddles in bits 4-7).
//! `status0`:  low nibble = battery level 0..=10, high nibble = charge state
//!             (0 discharging, 1 charging, 2 full).

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct DsState {
    pub lx: u8,
    pub ly: u8,
    pub rx: u8,
    pub ry: u8,
    /// L2 analog trigger pressure, 0 (released) ..= 255 (fully pressed).
    pub l2: u8,
    /// R2 analog trigger pressure, 0 (released) ..= 255 (fully pressed).
    pub r2: u8,
    pub dpad: u8, // raw hat value 0..=8
    pub square: bool,
    pub cross: bool,
    pub circle: bool,
    pub triangle: bool,
    pub l1: bool,
    pub r1: bool,
    /// Digital L2 click bit. Parsed for completeness but not used for
    /// trigger pressure: the analog byte `l2` is authoritative (the click
    /// bit only flips at the end of travel and must not snap partial pulls).
    #[allow(dead_code)]
    pub l2_btn: bool,
    /// Digital R2 click bit (see [`DsState::l2_btn`]).
    #[allow(dead_code)]
    pub r2_btn: bool,
    pub create: bool,
    pub options: bool,
    pub l3: bool,
    pub r3: bool,
    pub ps: bool,
    pub touchpad: bool,
    pub mic_mute: bool,
    /// Battery percentage 0..=100 when the report carries it, else `None`.
    pub battery_percent: Option<u8>,
    /// `Some(true)` charging, `Some(false)` discharging, `None` unknown/full-less reports.
    pub charging: Option<bool>,
}

impl DsState {
    /// Neutral state: sticks centred (~128) and D-pad hat at 8 (released).
    /// Note hat value 0 means "up", so it must not come from `Default`.
    #[allow(dead_code)] // used by mapper tests
    pub fn neutral() -> Self {
        Self {
            lx: 128,
            ly: 128,
            rx: 128,
            ry: 128,
            dpad: 8,
            ..Default::default()
        }
    }
}

/// Parse one HID read into [`DsState`]. Returns `None` for reports that are
/// not DualSense gamepad input (e.g. touchpad/mic side reports).
pub fn parse_report(data: &[u8]) -> Option<DsState> {
    if data.is_empty() {
        return None;
    }
    let base = match data[0] {
        0x01 => 1, // USB full report, or BT minimal report
        0x31 => 2, // BT full report
        // Some stacks strip the report-id byte; a bare 63-byte common payload.
        _ if data.len() == 63 => 0,
        _ => return None,
    };
    // Need at least through buttons2 (common offset 9).
    if data.len() < base + 10 {
        return None;
    }
    let b = |i: usize| data[base + i];
    let buttons0 = b(7);
    let buttons1 = b(8);
    let buttons2 = b(9);

    let (battery_percent, charging) = if data.len() >= base + 53 {
        let status0 = b(52);
        let level = status0 & 0x0F;
        match (status0 >> 4) & 0x0F {
            0 => (Some((level * 10 + 5).min(100)), Some(false)),
            1 => (Some((level * 10 + 5).min(100)), Some(true)),
            2 => (Some(100), Some(true)),
            _ => (None, None),
        }
    } else {
        (None, None)
    };

    Some(DsState {
        lx: b(0),
        ly: b(1),
        rx: b(2),
        ry: b(3),
        l2: b(4),
        r2: b(5),
        dpad: buttons0 & 0x0F,
        square: buttons0 & 0x10 != 0,
        cross: buttons0 & 0x20 != 0,
        circle: buttons0 & 0x40 != 0,
        triangle: buttons0 & 0x80 != 0,
        l1: buttons1 & 0x01 != 0,
        r1: buttons1 & 0x02 != 0,
        l2_btn: buttons1 & 0x04 != 0,
        r2_btn: buttons1 & 0x08 != 0,
        create: buttons1 & 0x10 != 0,
        options: buttons1 & 0x20 != 0,
        l3: buttons1 & 0x40 != 0,
        r3: buttons1 & 0x80 != 0,
        ps: buttons2 & 0x01 != 0,
        touchpad: buttons2 & 0x02 != 0,
        mic_mute: buttons2 & 0x04 != 0,
        battery_percent,
        charging,
    })
}

// ---------------------------------------------------------------------------
// Adaptive-trigger neutral (off) output report
// ---------------------------------------------------------------------------

/// DualSense output report id for USB.
const OUTPUT_REPORT_USB: u8 = 0x02;
/// DualSense output report id for Bluetooth.
const OUTPUT_REPORT_BT: u8 = 0x31;
/// Bluetooth output report tag (constant `0x10`).
const OUTPUT_TAG_BT: u8 = 0x10;
/// `valid_flag0` bits enabling the right / left adaptive-trigger effect
/// blocks (bits 2 and 3).
const VALID_FLAG0_TRIGGER_EFFECTS: u8 = 0x0C;
/// `valid_flag1` bit 2: lightbar RGB control enable.
const VALID_FLAG1_LIGHTBAR_CONTROL: u8 = 0x04;
/// Common-payload offset of the lightbar RGB bytes (`lightbar_red`,
/// `lightbar_green`, `lightbar_blue`).
const COMMON_LIGHTBAR_RGB: usize = 44;
/// Effect mode that turns a trigger's adaptive resistance off: `0x05`
/// (the same value dualsensectl / DS4Windows send as "Off").
pub const TRIGGER_EFFECT_OFF: u8 = 0x05;
/// CRC32 seed byte used for Bluetooth output reports.
const BT_OUTPUT_CRC_SEED: u8 = 0xA2;

/// Standard CRC-32 (IEEE 802.3, reflected, init `0xFFFFFFFF`, final xor),
/// computed over `seed` bytes followed by `data`.
fn crc32(seed: &[u8], data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in seed.iter().chain(data.iter()) {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Build the DualSense output report that returns both adaptive triggers to
/// their standard off / neutral mode (normal pull, no resistance), clearing
/// any effect another app may have left active. Adaptive triggers never
/// change the analog trigger values in the input report — this only keeps
/// the physical pull feeling like a plain trigger.
///
/// Layout (`dualsense_output_report_common`, payload after the report id):
/// * `valid_flag0` bit 2 = right trigger effect enable, bit 3 = left;
/// * right trigger effect mode byte at common offset 10 (the 11-byte
///   right-effect block spans 10..=20, left-effect block 21..=31), all
///   other effect parameters zero.
///
/// USB: `0x02` + 47-byte common + 15 reserved = 63 bytes.
/// Bluetooth: `0x31` + seq/tag + tag `0x10` + 47-byte common + 24 reserved
/// + little-endian CRC32 = 78 bytes. `seq` (0..=15) is the Bluetooth output
/// sequence number; it is ignored for USB.
pub fn neutral_trigger_output_report(bluetooth: bool, seq: u8) -> Vec<u8> {
    if bluetooth {
        let mut r = vec![0u8; 78];
        r[0] = OUTPUT_REPORT_BT;
        r[1] = (seq & 0x0F) << 4; // sequence number in the high nibble, tag 0
        r[2] = OUTPUT_TAG_BT;
        let common = 3;
        r[common] = VALID_FLAG0_TRIGGER_EFFECTS;
        r[common + 10] = TRIGGER_EFFECT_OFF; // right trigger effect mode
        r[common + 21] = TRIGGER_EFFECT_OFF; // left trigger effect mode
                                             // CRC32 is computed over seed 0xA2 followed by all bytes before the
                                             // CRC field itself (report id included).
        let crc = crc32(&[BT_OUTPUT_CRC_SEED], &r[..74]);
        r[74..78].copy_from_slice(&crc.to_le_bytes());
        r
    } else {
        let mut r = vec![0u8; 63];
        r[0] = OUTPUT_REPORT_USB;
        let common = 1;
        r[common] = VALID_FLAG0_TRIGGER_EFFECTS;
        r[common + 10] = TRIGGER_EFFECT_OFF;
        r[common + 21] = TRIGGER_EFFECT_OFF;
        r
    }
}

/// Build a DualSense output report that sets the RGB lightbar to `rgb`
/// (`[0, 0, 0]` turns it off). Only the lightbar-control bit in `valid_flag1`
/// and the three RGB bytes are set: `valid_flag0` stays zero and the rumble
/// motors / adaptive-trigger blocks are left untouched, so updating the
/// lightbar never interferes with triggers or rumble.
///
/// USB: `0x02` + 47-byte common + 15 reserved = 63 bytes.
/// Bluetooth: `0x31` + seq/tag + tag `0x10` + 47-byte common + 24 reserved
/// + little-endian CRC32 = 78 bytes.
pub fn lightbar_output_report(bluetooth: bool, seq: u8, rgb: [u8; 3]) -> Vec<u8> {
    if bluetooth {
        let mut r = vec![0u8; 78];
        r[0] = OUTPUT_REPORT_BT;
        r[1] = (seq & 0x0F) << 4;
        r[2] = OUTPUT_TAG_BT;
        let common = 3;
        r[common + 1] = VALID_FLAG1_LIGHTBAR_CONTROL;
        r[common + COMMON_LIGHTBAR_RGB..common + COMMON_LIGHTBAR_RGB + 3].copy_from_slice(&rgb);
        let crc = crc32(&[BT_OUTPUT_CRC_SEED], &r[..74]);
        r[74..78].copy_from_slice(&crc.to_le_bytes());
        r
    } else {
        let mut r = vec![0u8; 63];
        r[0] = OUTPUT_REPORT_USB;
        let common = 1;
        r[common + 1] = VALID_FLAG1_LIGHTBAR_CONTROL;
        r[common + COMMON_LIGHTBAR_RGB..common + COMMON_LIGHTBAR_RGB + 3].copy_from_slice(&rgb);
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usb_report() -> Vec<u8> {
        let mut v = vec![0u8; 64];
        v[0] = 0x01;
        v[1] = 10; // lx
        v[2] = 250; // ly
        v[3] = 128; // rx
        v[4] = 128; // ry
        v[5] = 200; // l2 analog pressure
        v[6] = 42; // r2 analog pressure
        v[8] = 0x20 | 2; // cross + dpad=right
        v[9] = 0x01 | 0x20; // l1 + options
        v[10] = 0x01; // ps
        v[53] = 0x17; // charging state 1, level 7 -> 75%
        v
    }

    #[test]
    fn parses_usb_report() {
        let s = parse_report(&usb_report()).unwrap();
        assert_eq!((s.lx, s.ly), (10, 250));
        // True 8-bit analog trigger pressures, not the digital click bits.
        assert_eq!((s.l2, s.r2), (200, 42));
        assert!(!s.l2_btn && !s.r2_btn);
        assert!(s.cross && s.l1 && s.options && s.ps);
        assert_eq!(s.dpad, 2);
        assert_eq!(s.battery_percent, Some(75));
        assert_eq!(s.charging, Some(true));
    }

    #[test]
    fn parses_bt_report_with_extra_header_byte() {
        let mut v = vec![0u8; 78];
        v[0] = 0x31;
        v[1] = 0x02; // BT tag/seq byte skipped by the base offset
        v[2] = 10;
        v[3] = 250;
        // Trigger analog bytes live at common offsets 5 (l2) and 6 (r2),
        // i.e. data indices 6 and 7 after the two-byte BT header.
        v[6] = 137;
        v[7] = 222;
        v[9] = 0x80 | 4; // triangle + dpad=down (common offset 7 + base 2)
        v[54] = 0x03; // status0: discharging, level 3 -> 35%
        let s = parse_report(&v).unwrap();
        assert_eq!((s.lx, s.ly), (10, 250));
        assert_eq!((s.l2, s.r2), (137, 222));
        assert!(s.triangle);
        assert_eq!(s.dpad, 4);
        assert_eq!(s.battery_percent, Some(35));
        assert_eq!(s.charging, Some(false));
    }

    #[test]
    fn crc32_matches_standard_check_value() {
        assert_eq!(crc32(&[], b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn neutral_trigger_report_usb_layout() {
        let r = neutral_trigger_output_report(false, 0);
        assert_eq!(r.len(), 63);
        assert_eq!(r[0], 0x02); // USB output report id
        assert_eq!(r[1], 0x0C); // valid_flag0: right + left trigger effect
        assert_eq!(r[11], TRIGGER_EFFECT_OFF); // common offset 10: R2 effect
        assert_eq!(r[22], TRIGGER_EFFECT_OFF); // common offset 21: L2 effect
                                               // Nothing else is touched (no rumble, audio, LEDs or flags).
        let touched = [0usize, 1, 11, 22];
        for (i, b) in r.iter().enumerate() {
            if !touched.contains(&i) {
                assert_eq!(*b, 0, "unexpected byte at offset {i}");
            }
        }
    }

    #[test]
    fn neutral_trigger_report_bt_layout_and_crc() {
        let r = neutral_trigger_output_report(true, 3);
        assert_eq!(r.len(), 78);
        assert_eq!(r[0], 0x31); // BT output report id
        assert_eq!(r[1], 0x30); // sequence 3 in the high nibble, tag 0
        assert_eq!(r[2], 0x10); // BT output tag
        assert_eq!(r[3], 0x0C); // valid_flag0
        assert_eq!(r[13], TRIGGER_EFFECT_OFF); // common offset 10: R2 effect
        assert_eq!(r[24], TRIGGER_EFFECT_OFF); // common offset 21: L2 effect
        let crc = u32::from_le_bytes([r[74], r[75], r[76], r[77]]);
        assert_eq!(crc, crc32(&[BT_OUTPUT_CRC_SEED], &r[..74]));
        // The CRC covers the report id too: verify against an independent
        // hand-assembled prefix+data form (seed, report id, rest).
        let mut all = vec![BT_OUTPUT_CRC_SEED];
        all.extend_from_slice(&r[..74]);
        assert_eq!(crc, crc32(&[], &all));
    }

    #[test]
    fn lightbar_report_usb_layout_does_not_touch_triggers_or_rumble() {
        let r = lightbar_output_report(false, 0, [10, 132, 255]);
        assert_eq!(r.len(), 63);
        assert_eq!(r[0], 0x02);
        assert_eq!(r[1], 0x00); // valid_flag0: no rumble / trigger flags
        assert_eq!(r[2], 0x04); // valid_flag1: lightbar control only
        assert_eq!(&r[45..48], &[10, 132, 255]); // common offsets 44..47
        let touched = [0usize, 2, 45, 46, 47];
        for (i, b) in r.iter().enumerate() {
            if !touched.contains(&i) {
                assert_eq!(*b, 0, "unexpected byte at offset {i}");
            }
        }
    }

    #[test]
    fn lightbar_report_bt_layout_and_crc() {
        let r = lightbar_output_report(true, 5, [255, 0, 128]);
        assert_eq!(r.len(), 78);
        assert_eq!(r[0], 0x31);
        assert_eq!(r[1], 0x50); // sequence 5, tag 0
        assert_eq!(r[2], 0x10);
        assert_eq!(r[3], 0x00); // valid_flag0
        assert_eq!(r[4], 0x04); // valid_flag1
        assert_eq!(&r[47..50], &[255, 0, 128]); // common offsets 44..47
        let crc = u32::from_le_bytes([r[74], r[75], r[76], r[77]]);
        assert_eq!(crc, crc32(&[BT_OUTPUT_CRC_SEED], &r[..74]));
        let touched = [0usize, 1, 2, 4, 47, 48, 49, 74, 75, 76, 77];
        for (i, b) in r.iter().enumerate() {
            if !touched.contains(&i) {
                assert_eq!(*b, 0, "unexpected byte at offset {i}");
            }
        }
    }

    #[test]
    fn rejects_unknown_and_short_reports() {
        assert!(parse_report(&[]).is_none());
        assert!(parse_report(&[0x02, 1, 2, 3]).is_none());
        assert!(parse_report(&[0x01, 1, 2]).is_none());
    }
}
