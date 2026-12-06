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

/// Free text that may name an Account (a notice, an error, a notification body, a file path):
/// while `active`, every occurrence of each of `names` becomes `MASK` and no e-mail survives;
/// the rest of the text (the useful, non-identifying status) stays. Off, the text is unchanged.
/// Names shorter than 3 characters are masked only where they stand as a word of their own:
/// anywhere else masking them would eat ordinary letters ("Li" in "Limit").
pub fn redact_text(text: &str, names: &[&str], active: bool) -> String {
    if !active {
        return text.to_owned();
    }
    let mut out = text.to_owned();
    let mut names: Vec<&str> = names.iter().copied().filter(|n| !n.trim().is_empty()).collect();
    // Longer names first, so a name holding a shorter one is masked whole.
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    for n in names {
        out = if n.trim().chars().count() >= 3 {
            out.replace(n, MASK)
        } else {
            replace_word(&out, n)
        };
    }
    strip_emails(&out)
}

/// `text` with each occurrence of `word` that no letter or digit touches on either side masked.
fn replace_word(text: &str, word: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(word) {
        let (before, after) = (&rest[..i], &rest[i + word.len()..]);
        let edge = |c: Option<char>| !c.is_some_and(char::is_alphanumeric);
        let whole = edge(before.chars().next_back()) && edge(after.chars().next());
        // A match is whole only against the text already passed, too.
        let whole = whole && !(before.is_empty() && out.chars().next_back().is_some_and(char::is_alphanumeric));
        out.push_str(before);
        out.push_str(if whole { MASK } else { word });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The popup's top line (sign-in progress and outcome, share outcome) under Privacy Mode: as
/// `redact_text`, and the name after a sign-in's "<Provider>: added " is masked whatever it is
/// (a new Account's label need not be in any Snapshot yet).
pub fn top_line(line: &str, names: &[&str], active: bool) -> String {
    const ADDED: &str = ": added ";
    match line.find(ADDED) {
        Some(i) if active => format!("{}{ADDED}{MASK}", redact_text(&line[..i], names, true)),
        _ => redact_text(line, names, active),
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

    // Requirement (owner 2026-12-06: mask "Codex: added <name>" always under Privacy Mode): a sign-in's
    // added line keeps the Provider and hides any name, known or not; off, it is unchanged.
    #[hegel::test(test_cases = 300)]
    fn added_lines_hide_any_name(tc: TestCase) {
        let provider = tc.draw(gs::sampled_from(vec!["Codex", "Grok", "GitHub Copilot"]));
        let name = tc.draw(
            gs::text()
                .alphabet("abcdefghijklmnopqrstuvwxyz ")
                .min_size(1)
                .max_size(12),
        );
        let line = format!("{provider}: added {name}");
        let out = top_line(&line, &[], true);
        assert_eq!(out, format!("{provider}: added {MASK}"));
        assert_eq!(top_line(&line, &[], false), line);
    }

    // Requirement (review C privacy.rs:58 and the Settings status lines): a one- or two-character
    // name is masked where it stands as a word of its own, and ordinary words holding its letters
    // ("Li" in "Limit") are left whole.
    #[hegel::test(test_cases = 300)]
    fn short_names_are_masked_as_whole_words(tc: TestCase) {
        let name = tc.draw(gs::text().alphabet("LiQZ").min_size(1).max_size(2));
        let sep = tc.draw(gs::sampled_from(vec![" ", ": ", "; ", " (", "…"]));
        let text = format!("Removing{sep}{name}{sep}Limit");
        let out = redact_text(&text, &[&name], true);
        assert_eq!(out, format!("Removing{sep}{MASK}{sep}Limit"), "{text:?}");
        let inside = format!("x{name}x");
        assert_eq!(redact_text(&inside, &[&name], true), inside);
    }

    // Requirement (Privacy Mode hides names and e-mails in everything Headroom shows, docs/spec.md;
    // review P1 view/model.rs:315, notices.rs:67): free text around an Account name keeps its
    // non-identifying words but loses the name and every e-mail while Privacy Mode is on, and is
    // unchanged while it is off.
    #[hegel::test(test_cases = 500)]
    fn free_text_loses_names_and_emails(tc: TestCase) {
        let name = tc.draw(
            gs::text()
                .alphabet("ABCDEFGHIJKLMNOPQRSTUVWXYZ")
                .min_size(3)
                .max_size(10),
        );
        let email = draw_email(&tc);
        let status = tc.draw(gs::sampled_from(vec![
            "Couldn't read the login",
            "Disabled",
            "Login expired",
        ]));
        let text = format!("{status}: /auth/{name}.json for {email} ({name})");
        let out = redact_text(&text, &[&name, ""], true);
        assert!(!out.contains(&name), "{text:?} -> {out:?}");
        assert!(!out.contains('@'), "{text:?} -> {out:?}");
        assert!(out.starts_with(status), "{text:?} -> {out:?}");
        assert_eq!(redact_text(&text, &[&name], false), text);
    }
}
