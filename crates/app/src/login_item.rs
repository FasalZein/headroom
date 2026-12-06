//! Launch at login as the person reads it: the switch position and one sentence for every
//! `rune::LoginItemStatus` and `rune::LoginItemError`, so the Settings window never shows a raw enum.
//!
//! macOS: `SMAppService.mainAppService.status` reports `notFound` for an app bundle that was never
//! registered (checked 2026-12-06 on macOS 27 with an ad-hoc signed bundle in a temp directory: notFound,
//! then register succeeds and the status is enabled). So `NotFound` reads as "off", not as a failure;
//! a binary outside an .app bundle fails at `enable` with `Unsupported`.

use rune::{LoginItemError, LoginItemStatus};

/// Where macOS lists login items; Windows keeps them in Task Manager's Startup apps.
const SYSTEM_PLACE: &str = if cfg!(windows) {
    "Task Manager → Startup apps"
} else {
    "System Settings → General → Login Items"
};

/// Whether the switch shows on: Headroom is registered, also while it waits for the person's approval.
pub fn switch_on(status: LoginItemStatus) -> bool {
    matches!(status, LoginItemStatus::Enabled | LoginItemStatus::RequiresApproval)
}

/// The line under "Launch at login" for a status; None when it is simply off.
pub fn status_line(status: LoginItemStatus) -> Option<String> {
    match status {
        LoginItemStatus::Enabled => Some("Headroom opens when you log in.".into()),
        LoginItemStatus::Disabled | LoginItemStatus::NotFound => None,
        LoginItemStatus::RequiresApproval => Some(format!(
            "Waiting for your approval: turn Headroom on in {SYSTEM_PLACE}."
        )),
        LoginItemStatus::Unsupported => Some("Launch at login is not available on this system.".into()),
    }
}

/// The message for a failed switch press.
pub fn error_line(error: &LoginItemError) -> String {
    match error {
        LoginItemError::Unsupported(_) if cfg!(target_os = "macos") => {
            "Launch at login needs macOS 13 or later and Headroom running from Headroom.app.".into()
        }
        LoginItemError::Unsupported(_) => "Launch at login is not available on this system.".into(),
        LoginItemError::Denied(_) => format!("Launch at login was not allowed: turn Headroom on in {SYSTEM_PLACE}."),
        LoginItemError::Failed(why) | LoginItemError::Invalid(why) => match why.trim().trim_end_matches('.') {
            "" => "Launch at login could not be changed.".into(),
            why => format!("Launch at login could not be changed: {why}."),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::TestCase;
    use hegel::generators as gs;

    const STATUSES: [LoginItemStatus; 5] = [
        LoginItemStatus::Enabled,
        LoginItemStatus::Disabled,
        LoginItemStatus::RequiresApproval,
        LoginItemStatus::NotFound,
        LoginItemStatus::Unsupported,
    ];

    /// The Debug names of every status and error variant: the raw enum text the window must not show.
    const ENUM_NAMES: [&str; 9] = [
        "Enabled",
        "Disabled",
        "RequiresApproval",
        "NotFound",
        "Unsupported",
        "Invalid",
        "Denied",
        "Failed",
        "login item ",
    ];

    fn assert_sentence(line: &str, detail: &str) {
        let detail = detail.trim().trim_end_matches('.');
        let own = if detail.is_empty() {
            line.to_owned()
        } else {
            line.replace(detail, "")
        };
        for name in ENUM_NAMES {
            assert!(!own.contains(name), "{line:?} shows {name:?}");
        }
        assert!(line.ends_with('.'), "{line:?} is not a sentence");
        assert!(
            line.chars().next().is_some_and(char::is_uppercase),
            "{line:?} is not a sentence"
        );
    }

    // Requirement (owner bug report 2026-12-06): Settings → General shows a sentence for every login
    // item status, never the enum name ("NotFound"); a never-registered app (NotFound) reads as off.
    #[hegel::test(test_cases = 50)]
    fn status_line_is_a_sentence_and_not_found_reads_as_off(tc: TestCase) {
        let status = tc.draw(gs::sampled_from(&STATUSES));
        if let Some(line) = status_line(status) {
            assert_sentence(&line, "\u{0}");
        }
        if status == LoginItemStatus::NotFound {
            assert_eq!(status_line(status), status_line(LoginItemStatus::Disabled));
        }
    }

    // Requirement (rune login_item docs): RequiresApproval is registered and waiting for approval,
    // so the switch is on for it and for Enabled, off for every other status.
    #[hegel::test(test_cases = 50)]
    fn switch_is_on_exactly_when_registered(tc: TestCase) {
        let status = tc.draw(gs::sampled_from(&STATUSES));
        let registered = status == LoginItemStatus::Enabled || status == LoginItemStatus::RequiresApproval;
        assert_eq!(switch_on(status), registered, "{status:?}");
    }

    // Requirement (owner bug report 2026-12-06): a failed press shows a sentence, never the error
    // enum or rune's "login item failed: …" Display text; Denied, and Unsupported on macOS, say what to do
    // (off macOS an unsupported system has no step to take).
    #[hegel::test(test_cases = 500)]
    fn error_line_is_a_sentence(tc: TestCase) {
        let detail = tc.draw(gs::text());
        let kind = tc.draw(gs::sampled_from(&[0u8, 1, 2, 3]));
        let error = match kind {
            0 => LoginItemError::Invalid(detail.clone()),
            1 => LoginItemError::Unsupported(detail.clone()),
            2 => LoginItemError::Denied(detail.clone()),
            _ => LoginItemError::Failed(detail.clone()),
        };
        let line = error_line(&error);
        assert_sentence(&line, &detail);
        let has_step = match error {
            LoginItemError::Denied(_) => true,
            LoginItemError::Unsupported(_) => cfg!(target_os = "macos"),
            _ => false,
        };
        if has_step {
            assert!(line.contains("Headroom"), "{line:?} names no next step");
        }
    }
}
