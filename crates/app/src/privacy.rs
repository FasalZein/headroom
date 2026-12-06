//! Privacy Mode (OpenUsage `HideFromScreenShareSetting`, docs/spec.md): a manual switch on every OS
//! (owner decision 2026-12-06: no screen-share detection). While it is on, every view model shows no
//! Account names or e-mails and the tray shows no names. `redact` is the one redaction function the
//! view models call (through `interact::shown_name` / `card_name`).

/// What a redacted name or e-mail reads.
pub const MASK: &str = "•••";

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
}
