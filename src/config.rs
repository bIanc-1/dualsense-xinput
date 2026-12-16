//! Profile persistence: one small TOML file under `%APPDATA%\DualSenseXInput\`.
//! Loaded once at startup; written only when a setting actually changes in
//! the UI (never from the input hot path).

use std::path::PathBuf;

use crate::mapper::Profile;

pub fn config_path() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.is_empty() {
            return PathBuf::from(appdata)
                .join("DualSenseXInput")
                .join("profile.toml");
        }
    }
    // Portable fallback (e.g. running from a USB stick).
    PathBuf::from("profile.toml")
}

pub fn load_profile() -> Profile {
    let path = config_path();
    let mut profile = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| toml::from_str::<Profile>(&text).ok())
        .unwrap_or_default();
    migrate_trigger_defaults(&mut profile);
    profile.sanitize();
    profile
}

/// Migration: earlier builds defaulted `trigger_threshold` to 0.05, which
/// clipped light trigger pulls and rescaled the rest. A saved "Default"
/// profile still carrying exactly that old default is upgraded to the new
/// natural 1:1 trigger mapping (threshold 0.0, linear). Other presets and
/// user-shaped values are left untouched.
fn migrate_trigger_defaults(profile: &mut Profile) {
    if profile.name == "Default" && (profile.trigger_threshold - 0.05).abs() < 1e-6 {
        profile.trigger_threshold = 0.0;
        profile.trigger_curve = crate::mapper::TriggerCurve::Linear;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_default_threshold_is_migrated_to_natural_1_to_1() {
        let mut p = Profile::default();
        p.trigger_threshold = 0.05; // what earlier builds saved as "Default"
        migrate_trigger_defaults(&mut p);
        assert_eq!(p.trigger_threshold, 0.0);
        assert_eq!(p.trigger_curve, crate::mapper::TriggerCurve::Linear);
    }

    #[test]
    fn deliberate_non_default_thresholds_are_not_migrated() {
        let mut p = Profile::default();
        p.name = "Custom".into();
        p.trigger_threshold = 0.05;
        migrate_trigger_defaults(&mut p);
        assert_eq!(p.trigger_threshold, 0.05);

        let mut q = Profile::default();
        q.trigger_threshold = 0.2;
        migrate_trigger_defaults(&mut q);
        assert_eq!(q.trigger_threshold, 0.2);
    }
}

pub fn save_profile(profile: &Profile) -> std::io::Result<()> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = toml::to_string_pretty(profile)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(&path, text)
}
