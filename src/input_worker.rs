//! The input/translation worker: one dedicated thread, completely separate
//! from UI rendering.
//!
//! * Blocks in `hid_read_timeout` (8 ms) â€” the kernel wakes it on the next
//!   controller report, so an idle-but-connected controller costs ~0% CPU.
//! * When no controller is present it polls HID enumeration 2â€“3Ã—/second in
//!   short interruptible sleeps, so start/stop stays responsive.
//! * Identical mapped reports are suppressed, so a neutral controller
//!   (reporting 250â€“1000 Hz of "nothing changed") costs no ViGEm syscalls.
//! * The UI is only woken (`request_repaint`) when visible state changes:
//!   connect/disconnect, battery step, error. Never per packet.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use hidapi::{BusType, DeviceInfo, HidApi};

use crate::mapper::{self, Profile};
use crate::vigem::{VirtualPad, XInputReport};
use crate::waker::Waker;

pub const SONY_VID: u16 = 0x054C;
pub const DUALSENSE_PIDS: [u16; 2] = [0x0CE6, 0x0DF2]; // DualSense, DualSense Edge

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SharedState {
    pub running: bool,
    pub ds_connected: bool,
    pub ds_label: String,
    pub battery_percent: Option<u8>,
    pub charging: Option<bool>,
    pub vigem_ready: bool,
    pub error: Option<String>,
}

pub struct Shared {
    pub state: Mutex<SharedState>,
    pub profile: RwLock<Profile>,
    pub profile_version: AtomicU64,
    pub packets_sent: AtomicU64,
    pub packets_suppressed: AtomicU64,
    /// Latest raw 8-bit analog trigger values from the controller
    /// (0..=255 each), stored lock-free off the UI thread.
    pub l2_pressure: AtomicU8,
    pub r2_pressure: AtomicU8,
}

impl Shared {
    pub fn new(profile: Profile) -> Self {
        Self {
            state: Mutex::new(SharedState::default()),
            profile: RwLock::new(profile),
            profile_version: AtomicU64::new(0),
            packets_sent: AtomicU64::new(0),
            packets_suppressed: AtomicU64::new(0),
            l2_pressure: AtomicU8::new(0),
            r2_pressure: AtomicU8::new(0),
        }
    }

    pub fn snapshot(&self) -> SharedState {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn set_profile(&self, profile: Profile) {
        *self.profile.write().unwrap_or_else(|p| p.into_inner()) = profile;
        self.profile_version.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Transport {
    Usb,
    Bluetooth,
    Unknown,
}

impl Transport {
    fn label(self) -> &'static str {
        match self {
            Self::Usb => "USB",
            Self::Bluetooth => "Bluetooth",
            Self::Unknown => "HID",
        }
    }
}

struct Found {
    info: DeviceInfo,
    label: String,
    transport: Transport,
}

fn find_dualsense(api: &HidApi) -> Option<Found> {
    let found = api
        .device_list()
        .find(|info| info.vendor_id() == SONY_VID && DUALSENSE_PIDS.contains(&info.product_id()))?
        .clone();
    let transport = match found.bus_type() {
        BusType::Bluetooth => Transport::Bluetooth,
        BusType::Usb => Transport::Usb,
        _ => transport_from_path(found.path()),
    };
    let name = found
        .product_string()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if found.product_id() == 0x0DF2 {
                "DualSense Edge".to_string()
            } else {
                "DualSense".to_string()
            }
        });
    Some(Found {
        info: found,
        label: format!("{name} ({})", transport.label()),
        transport,
    })
}

fn transport_from_path(path: &std::ffi::CStr) -> Transport {
    let s = path.to_string_lossy().to_lowercase();
    if s.contains("bth") || s.contains("bluetooth") {
        Transport::Bluetooth
    } else {
        Transport::Unknown
    }
}

/// Sleep in short slices so stopping the worker is near-instant.
/// Returns `false` when `stop` was signalled.
fn sleep_checking(stop: &AtomicBool, dur: Duration) -> bool {
    let deadline = Instant::now() + dur;
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(25)));
    }
    !stop.load(Ordering::Relaxed)
}

// --- small state setters that only wake the UI on an actual change --------

fn notify(waker: &Waker, changed: bool) {
    if changed {
        waker.wake();
    }
}

fn set_running(shared: &Shared, waker: &Waker, v: bool, vigem_ready: bool) {
    let mut s = shared.state.lock().unwrap_or_else(|p| p.into_inner());
    let changed = s.running != v || s.vigem_ready != vigem_ready;
    s.running = v;
    s.vigem_ready = vigem_ready;
    drop(s);
    notify(waker, changed);
}

fn set_error(shared: &Shared, waker: &Waker, err: Option<String>) {
    let mut s = shared.state.lock().unwrap_or_else(|p| p.into_inner());
    let changed = s.error != err;
    s.error = err;
    drop(s);
    notify(waker, changed);
}

fn set_connected(shared: &Shared, waker: &Waker, connected: bool, label: &str) {
    let mut s = shared.state.lock().unwrap_or_else(|p| p.into_inner());
    let changed = s.ds_connected != connected || (connected && s.ds_label != label);
    s.ds_connected = connected;
    if connected {
        s.ds_label = label.to_string();
    } else {
        s.ds_label.clear();
        s.battery_percent = None;
        s.charging = None;
        shared.l2_pressure.store(0, Ordering::Relaxed);
        shared.r2_pressure.store(0, Ordering::Relaxed);
    }
    drop(s);
    notify(waker, changed);
}

fn set_battery(shared: &Shared, waker: &Waker, pct: Option<u8>, charging: Option<bool>) {
    let mut s = shared.state.lock().unwrap_or_else(|p| p.into_inner());
    let changed = s.battery_percent != pct || s.charging != charging;
    if changed {
        s.battery_percent = pct;
        s.charging = charging;
    }
    drop(s);
    notify(waker, changed);
}

/// Write a lightbar output report and advance the Bluetooth output sequence
/// number. Best-effort: a failed write must never interrupt translation.
fn send_lightbar(device: &hidapi::HidDevice, bluetooth: bool, seq: &mut u8, rgb: [u8; 3]) {
    let report = crate::ds5::lightbar_output_report(bluetooth, *seq, rgb);
    *seq = (*seq + 1) & 0x0F;
    let _ = device.write(&report);
}

// ---------------------------------------------------------------------------

pub fn run(shared: Arc<Shared>, stop: Arc<AtomicBool>, waker: Waker) {
    set_running(&shared, &waker, true, false);
    set_error(&shared, &waker, None);

    let api = match HidApi::new() {
        Ok(api) => api,
        Err(e) => {
            set_error(
                &shared,
                &waker,
                Some(format!("HID subsystem unavailable: {e}")),
            );
            while sleep_checking(&stop, Duration::from_millis(100)) {}
            set_running(&shared, &waker, false, false);
            return;
        }
    };

    // The virtual pad is created lazily and retried, so a missing or broken
    // driver never hides the controller: detection, battery reporting and
    // hot-plug keep working, and the UI can show the controller *and* the
    // driver problem at the same time instead of a misleading "not detected".
    let mut pad: Option<VirtualPad> = None;
    let mut next_pad_attempt = Instant::now();

    'outer: while !stop.load(Ordering::Relaxed) {
        if pad.is_none() && Instant::now() >= next_pad_attempt {
            match VirtualPad::create() {
                Ok(p) => {
                    let _ = p.update(XInputReport::default());
                    pad = Some(p);
                    set_error(&shared, &waker, None);
                    set_running(&shared, &waker, true, true);
                }
                Err(e) => {
                    set_error(&shared, &waker, Some(e));
                    set_running(&shared, &waker, true, false);
                    // Don't hammer the driver: retry every few seconds, so
                    // installing/repairing ViGEmBus works without a restart.
                    next_pad_attempt = Instant::now() + Duration::from_secs(3);
                }
            }
        }

        let found = match find_dualsense(&api) {
            Some(f) => f,
            None => {
                set_connected(&shared, &waker, false, "");
                if !sleep_checking(&stop, Duration::from_millis(400)) {
                    break 'outer;
                }
                continue 'outer;
            }
        };

        let device = match api.open_path(found.info.path()) {
            Ok(d) => d,
            Err(_) => {
                // Vanished between enumeration and open â€” next pass retries.
                if !sleep_checking(&stop, Duration::from_millis(200)) {
                    break 'outer;
                }
                continue 'outer;
            }
        };

        let bluetooth = found.transport == Transport::Bluetooth;
        if bluetooth {
            // Ask the Bluetooth transport for full-rate (0x31) reports.
            // Harmless no-op on stacks that already send them.
            let _ = device.send_feature_report(&[0x05, 0xFF, 0, 0, 0, 0, 0, 0, 0]);
        }
        let mut out_seq: u8 = 0;

        // Adaptive triggers stay in the standard off / normal-resistance
        // mode (like DSX's default): the app never programs an effect, and on
        // connect we explicitly send the neutral "effect off" report so any
        // resistance left active by another app is cleared. Best-effort â€”
        // the controller's power-on state is already off.
        let trigger_reset = crate::ds5::neutral_trigger_output_report(bluetooth, out_seq);
        out_seq = (out_seq + 1) & 0x0F;
        let _ = device.write(&trigger_reset);

        // Adopt the current profile immediately so the lightbar shows the
        // saved color/brightness as soon as the controller connects.
        let mut cached_version = shared.profile_version.load(Ordering::Relaxed);
        let mut cached_profile = shared
            .profile
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let mut last_lightbar_rgb = cached_profile.lightbar_output_rgb();
        send_lightbar(&device, bluetooth, &mut out_seq, last_lightbar_rgb);

        set_connected(&shared, &waker, true, &found.label);

        let mut buf = [0u8; 128];
        let mut last_sent: Option<XInputReport> = None;
        let mut last_report_at = Instant::now();
        let mut update_err: Option<u32> = None;

        'inner: while !stop.load(Ordering::Relaxed) {
            // Adopt profile edits between reports so mapping and lightbar
            // updates apply promptly (the version only changes on UI edits).
            let version = shared.profile_version.load(Ordering::Relaxed);
            if version != cached_version {
                let profile = shared
                    .profile
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                cached_profile = profile;
                cached_version = version;
                last_sent = None; // mapping changed: always re-send
            }
            {
                let rgb = cached_profile.lightbar_output_rgb();
                if rgb != last_lightbar_rgb {
                    send_lightbar(&device, bluetooth, &mut out_seq, rgb);
                    last_lightbar_rgb = rgb;
                }
            }

            match device.read_timeout(&mut buf, 8) {
                Ok(0) => {
                    // No report within 8 ms. A live controller reports
                    // continuously, so silence for >1 s means "gone".
                    if last_report_at.elapsed() > Duration::from_secs(1) {
                        break 'inner;
                    }
                }
                Ok(n) => {
                    last_report_at = Instant::now();
                    let Some(ds) = crate::ds5::parse_report(&buf[..n]) else {
                        continue 'inner;
                    };
                    // Latest raw analog trigger values (0..=255); stored in
                    // atomics so per-report writes never wake the UI thread.
                    shared.l2_pressure.store(ds.l2, Ordering::Relaxed);
                    shared.r2_pressure.store(ds.r2, Ordering::Relaxed);
                    if ds.battery_percent.is_some() || ds.charging.is_some() {
                        set_battery(&shared, &waker, ds.battery_percent, ds.charging);
                    }

                    // No virtual pad yet (driver missing/unusable): keep
                    // reporting the controller state and lightbar, just don't
                    // translate.
                    let Some(pad) = pad.as_ref() else {
                        continue 'inner;
                    };

                    let profile = &cached_profile;
                    let report = mapper::map(profile, &ds);

                    if last_sent == Some(report) {
                        shared.packets_suppressed.fetch_add(1, Ordering::Relaxed);
                        continue 'inner;
                    }
                    match pad.update(report) {
                        Ok(()) => {
                            last_sent = Some(report);
                            shared.packets_sent.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(code) => {
                            // Drop the pad; the outer loop rebuilds it.
                            update_err = Some(code);
                            break 'inner;
                        }
                    }
                }
                Err(_) => break 'inner, // typical on unplug
            }
        }

        // Disconnected (or stopping): centre the virtual sticks/buttons.
        if let Some(pad) = pad.as_ref() {
            let _ = pad.update(XInputReport::default());
        }
        set_connected(&shared, &waker, false, "");
        if let Some(code) = update_err {
            set_error(
                &shared,
                &waker,
                Some(format!(
                    "Virtual controller update failed: {} ({code:#010X}). \
                     Retrying â€” is ViGEmBus still installed?",
                    crate::vigem::error_name(code)
                )),
            );
            pad = None;
            next_pad_attempt = Instant::now() + Duration::from_secs(3);
        }
        // Next pass re-enumerates from scratch (device_list() queries the
        // OS each call), which is what makes hot-plug work.
    }

    if let Some(pad) = pad.as_ref() {
        let _ = pad.update(XInputReport::default());
    }
    set_running(&shared, &waker, false, false);
    // `pad` is unregistered and freed on drop, right here on the worker thread.
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Manual hardware check (needs a physical DualSense plugged in / paired):
    /// the controller must accept the neutral adaptive-trigger output report.
    /// `cargo test -- --ignored neutral_trigger_reset_is_accepted_by_hardware`
    #[test]
    #[ignore = "needs a physical DualSense connected"]
    fn neutral_trigger_reset_is_accepted_by_hardware() {
        let api = HidApi::new().expect("hidapi init");
        let found = find_dualsense(&api).expect("no DualSense found");
        let device = api.open_path(found.info.path()).expect("open DualSense");
        let report =
            crate::ds5::neutral_trigger_output_report(found.transport == Transport::Bluetooth, 0);
        device
            .write(&report)
            .expect("controller rejected the neutral trigger output report");
    }

    /// Manual hardware check: the controller must accept the lightbar RGB
    /// output report over the current transport (USB 0x02 / BT 0x31).
    /// `cargo test -- --ignored lightbar_report_is_accepted_by_hardware`
    #[test]
    #[ignore = "needs a physical DualSense connected"]
    fn lightbar_report_is_accepted_by_hardware() {
        let api = HidApi::new().expect("hidapi init");
        let found = find_dualsense(&api).expect("no DualSense found");
        let device = api.open_path(found.info.path()).expect("open DualSense");
        let report = crate::ds5::lightbar_output_report(
            found.transport == Transport::Bluetooth,
            0,
            [10, 132, 255],
        );
        device
            .write(&report)
            .expect("controller rejected the lightbar output report");
    }
}
