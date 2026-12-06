//! Privacy Mode (OpenUsage `HideFromScreenShareSetting`, docs/spec.md): while it is on and the
//! screen is being shared or recorded, every view model shows no Account names or e-mails and the
//! tray shows no names. `redact` is the one redaction function the view models call.

use std::sync::atomic::{AtomicBool, Ordering};

/// What a redacted name or e-mail reads.
pub const MASK: &str = "•••";

/// Is anything capturing the screen right now?
pub trait ScreenShare: Send + Sync {
    fn is_screen_shared(&self) -> bool;
}

/// The system probe. OpenUsage reads macOS's window-server flag `SLSIsScreenWatcherPresent`
/// (falling back to `CGSIsScreenWatcherPresent`) through `dlsym`; that needs `unsafe`, which
/// this workspace forbids (`unsafe_code = "forbid"`), and Rune has no capture API at the pinned
/// rev. Windows and Linux offer no general signal either. So for now it always answers false:
/// Privacy Mode then never applies by itself (docs/spec.md, open question).
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemScreenShare;

impl ScreenShare for SystemScreenShare {
    fn is_screen_shared(&self) -> bool {
        false
    }
}

/// A switchable fake for tests.
#[derive(Debug, Default)]
pub struct FakeScreenShare(pub AtomicBool);

impl FakeScreenShare {
    pub fn set(&self, shared: bool) {
        self.0.store(shared, Ordering::SeqCst);
    }
}

impl ScreenShare for FakeScreenShare {
    fn is_screen_shared(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Whether redaction applies now: Privacy Mode on and the screen shared.
pub fn applies(privacy_mode: bool, screen: &dyn ScreenShare) -> bool {
    privacy_mode && screen.is_screen_shared()
}

/// Every whitespace-separated word holding an `@` becomes `MASK`, so no e-mail address
/// survives, whatever surrounds it.
pub fn strip_emails(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if word.contains('@') {
            out.push_str(MASK);
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in text.chars() {
        if c.is_whitespace() {
            flush(&mut word, &mut out);
            out.push(c);
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// The redaction every view model calls on an Account name or any text that may hold one:
/// while `active`, the whole name is `MASK`; otherwise it is shown, minus any e-mail when
/// `hide_emails` (a shared card leaves e-mails out always).
pub fn redact(name: &str, active: bool, hide_emails: bool) -> String {
    if active {
        MASK.into()
    } else if hide_emails {
        strip_emails(name)
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::TestCase;
    use hegel::generators as gs;

    fn draw_email(tc: &TestCase) -> String {
        let local = tc.draw(
            gs::text()
                .alphabet("abcdefghijklmnopqrstuvwxyz0123456789._+-")
                .min_size(1)
                .max_size(12),
        );
        let domain = tc.draw(
            gs::text()
                .alphabet("abcdefghijklmnopqrstuvwxyz0123456789-")
                .min_size(1)
                .max_size(12),
        );
        let tld = tc.draw(gs::sampled_from(vec!["com", "io", "co.uk", "dev"]));
        format!("{local}@{domain}.{tld}")
    }

    // Requirement (docs/spec.md, Privacy Mode; shared cards leave e-mails out): an e-mail placed
    // anywhere in a name, with any text around it, never survives redaction with e-mails hidden,
    // and the redacted text keeps no '@' at all; while Privacy Mode applies, nothing of the name
    // is shown.
    #[hegel::test(test_cases = 1000)]
    fn redaction_never_leaks_an_email(tc: TestCase) {
        let email = draw_email(&tc);
        let before = tc.draw(gs::text().max_size(10));
        let after = tc.draw(gs::text().max_size(10));
        let name = format!("{before}{email}{after}");
        let out = redact(&name, false, true);
        assert!(!out.contains(&email), "{name:?} -> {out:?}");
        assert!(!out.contains('@'), "{name:?} -> {out:?}");
        assert_eq!(redact(&name, true, false), MASK);
        assert_eq!(redact(&name, true, true), MASK);
        // Text with no '@' is untouched.
        let plain = tc.draw(gs::text().max_size(20)).replace('@', "");
        assert_eq!(redact(&plain, false, true), plain);
        assert_eq!(redact(&name, false, false), name);
    }

    // Requirement (docs/spec.md, Privacy Mode): it applies only while on and the screen is shared.
    #[test]
    fn applies_only_while_on_and_shared() {
        let fake = FakeScreenShare::default();
        assert!(!applies(true, &fake));
        fake.set(true);
        assert!(applies(true, &fake));
        assert!(!applies(false, &fake));
        assert!(!applies(true, &SystemScreenShare));
    }
}
