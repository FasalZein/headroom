//! The 12/24-hour clock: Settings → General → Time format, whose Auto follows the system's
//! choice (docs/design.md, Copy: clock times follow it).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use headroom_core::TimeFormat;

/// The chosen Time format (settings): 0 Auto, 1 12-hour, 2 24-hour.
static FORMAT: AtomicU8 = AtomicU8::new(0);

/// Applies the Time format setting (at launch and after each settings change).
pub fn set_format(f: TimeFormat) {
    let v = match f {
        TimeFormat::Auto => 0,
        TimeFormat::H12 => 1,
        TimeFormat::H24 => 2,
    };
    FORMAT.store(v, Ordering::Relaxed);
}

fn format() -> TimeFormat {
    match FORMAT.load(Ordering::Relaxed) {
        1 => TimeFormat::H12,
        2 => TimeFormat::H24,
        _ => TimeFormat::Auto,
    }
}

/// Whether clock times use 24 hours: the Time format setting, Auto meaning the system's choice.
pub fn uses_24h() -> bool {
    format().uses_24h(system_24h())
}

/// Regions whose default clock is 12-hour (Unicode CLDR `timeFormat` h for these locales).
const TWELVE_HOUR_REGIONS: [&str; 12] = ["US", "CA", "AU", "NZ", "IN", "PH", "EG", "SA", "PK", "BD", "MY", "CO"];

/// Whether clock times use 24 hours. macOS: the "24-hour time" setting
/// (AppleICUForce24HourTime / AppleICUForce12HourTime), else the region's default; Windows: the
/// user's time format (sTimeFormat); otherwise the region of LANG, else 24 hours. Read once per run.
pub fn system_24h() -> bool {
    static H24: OnceLock<bool> = OnceLock::new();
    *H24.get_or_init(read)
}

fn defaults(key: &str) -> Option<String> {
    let out = std::process::Command::new("/usr/bin/defaults")
        .args(["read", "-g", key])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Windows' user setting: the short time pattern (Region → Time format), e.g. "HH:mm:ss" or
/// "h:mm:ss tt". Read through the safe windows-registry API.
#[cfg(windows)]
fn windows_time_pattern() -> Option<String> {
    windows_registry::CURRENT_USER
        .open("Control Panel\\International")
        .and_then(|k| k.get_string("sTimeFormat"))
        .ok()
}

/// Whether a Windows time pattern is a 24-hour clock: an `H` hour outside quoted literal text.
pub fn h24_for_time_pattern(pattern: &str) -> bool {
    pattern.split('\'').step_by(2).any(|p| p.contains('H'))
}

fn read() -> bool {
    #[cfg(windows)]
    if let Some(p) = windows_time_pattern() {
        return h24_for_time_pattern(&p);
    }
    if cfg!(target_os = "macos") {
        if defaults("AppleICUForce24HourTime").as_deref() == Some("1") {
            return true;
        }
        if defaults("AppleICUForce12HourTime").as_deref() == Some("1") {
            return false;
        }
        if let Some(locale) = defaults("AppleLocale") {
            return h24_for_locale(&locale);
        }
    }
    std::env::var("LC_TIME")
        .or_else(|_| std::env::var("LANG"))
        .map_or(true, |l| h24_for_locale(&l))
}

/// `en_US`, `en-US.UTF-8`, `de_DE@euro`, `en_US@rg=dezzzz` (macOS region override) → whether
/// that region's default clock is 24-hour.
pub fn h24_for_locale(locale: &str) -> bool {
    let rg = locale
        .split(['@', ';'])
        .find_map(|p| p.strip_prefix("rg="))
        .and_then(|r| r.get(..2))
        .map(str::to_ascii_uppercase);
    let region = rg.unwrap_or_else(|| {
        locale
            .split(['.', '@'])
            .next()
            .and_then(|l| l.split(['_', '-']).nth(1))
            .unwrap_or("")
            .to_owned()
    });
    !TWELVE_HOUR_REGIONS.contains(&region.as_str())
}

#[cfg(test)]
mod tests {
    use super::{TimeFormat, h24_for_locale, h24_for_time_pattern, set_format, system_24h, uses_24h};

    // Requirement (review chunk B P2 clock.rs:69): Auto on Windows follows the user's time format
    // (sTimeFormat): H is 24-hour, h is 12-hour, quoted text does not count. Microsoft's examples.
    #[test]
    fn windows_time_patterns() {
        assert!(h24_for_time_pattern("HH:mm:ss"));
        assert!(h24_for_time_pattern("H:mm"));
        assert!(!h24_for_time_pattern("h:mm:ss tt"));
        assert!(!h24_for_time_pattern("hh:mm tt"));
        assert!(!h24_for_time_pattern("h:mm 'Hrs'"));
    }

    // Requirement (OpenUsage parity: Time Format Auto/12/24): 12 and 24 override the system's
    // clock, Auto follows it. The only test that sets the format.
    #[test]
    fn time_format_overrides_the_system_clock() {
        set_format(TimeFormat::H12);
        assert!(!uses_24h());
        set_format(TimeFormat::H24);
        assert!(uses_24h());
        set_format(TimeFormat::Auto);
        assert_eq!(uses_24h(), system_24h());
    }

    // Requirement (design Copy: clock times follow the system): the region, or macOS's rg=
    // override, picks the default clock. Example-based: the mapping is a fixed table, no
    // property beyond it.
    #[test]
    fn region_picks_the_clock() {
        assert!(!h24_for_locale("en_US"));
        assert!(h24_for_locale("en_GB.UTF-8"));
        assert!(h24_for_locale("de-DE"));
        assert!(!h24_for_locale("en_GB@rg=inzzzz"));
        assert!(h24_for_locale("en_US@rg=dezzzz"));
        assert!(h24_for_locale("C"));
    }
}
