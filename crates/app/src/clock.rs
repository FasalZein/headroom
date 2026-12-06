//! The system's 12/24-hour clock choice (docs/design.md, Copy: clock times follow it).

use std::sync::OnceLock;

/// Regions whose default clock is 12-hour (Unicode CLDR `timeFormat` h for these locales).
const TWELVE_HOUR_REGIONS: [&str; 12] = ["US", "CA", "AU", "NZ", "IN", "PH", "EG", "SA", "PK", "BD", "MY", "CO"];

/// Whether clock times use 24 hours. macOS: the "24-hour time" setting
/// (AppleICUForce24HourTime / AppleICUForce12HourTime), else the region's default; other systems:
/// the region of LANG, else 24 hours. Read once per run.
pub fn uses_24h() -> bool {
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

fn read() -> bool {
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
    use super::h24_for_locale;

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
