//! The global shortcut that toggles the popup from anywhere (docs/design.md, General). Rune's own
//! global shortcuts at the pinned rev (Carbon `RegisterEventHotKey` on macOS, no Accessibility
//! permission; `RegisterHotKey` on Windows; an X11 grab or the GlobalShortcuts portal on Linux), so
//! no extra crate.

use super::*;
use headroom_core::PopupShortcut;
use rune::{Shortcut, ShortcutError, ShortcutId};

/// macOS: ⌘⇧U.
pub(super) const DEFAULT_MACOS: &str = "super+shift+u";
/// Windows: Ctrl+Shift+U.
pub(super) const DEFAULT_WINDOWS: &str = "ctrl+shift+u";
/// Linux: Ctrl+Alt+U (Ctrl+Shift+U is IBus/GTK Unicode input).
pub(super) const DEFAULT_LINUX: &str = "ctrl+alt+u";

/// This platform's default accelerator.
pub(super) fn default_accelerator() -> &'static str {
    if cfg!(target_os = "macos") {
        DEFAULT_MACOS
    } else if cfg!(windows) {
        DEFAULT_WINDOWS
    } else {
        DEFAULT_LINUX
    }
}

/// The shortcut a setting asks for; None when the user cleared it. A stored accelerator that no
/// longer parses is an error naming it.
pub(super) fn wanted(setting: &PopupShortcut) -> Result<Option<Shortcut>, ShortcutError> {
    match setting {
        PopupShortcut::Off => Ok(None),
        PopupShortcut::Default => default_accelerator().parse().map(Some),
        PopupShortcut::Custom(a) => a.parse().map(Some),
    }
}

/// The registered shortcut and its id.
static REGISTERED: Mutex<Option<(ShortcutId, Shortcut)>> = Mutex::new(None);

/// The shortcut registered now.
pub(super) fn current() -> Option<Shortcut> {
    lock(&REGISTERED).as_ref().map(|(_, s)| s.clone())
}

/// Registers `next` (None: none) before releasing the previous registration, so a refused chord
/// (in use elsewhere) keeps the old one. Runs on the UI thread (the Settings window, first poll).
pub(super) fn apply(next: Option<&Shortcut>) -> Result<(), ShortcutError> {
    let c = ctx();
    let mut reg = lock(&REGISTERED);
    if reg.as_ref().map(|(_, s)| s) == next {
        return Ok(());
    }
    let new = match next {
        Some(s) => Some((c.app.register_shortcut(s.clone(), |_, tx| toggle_popup(tx))?, s.clone())),
        None => None,
    };
    if let Some((old, _)) = reg.take()
        && let Err(e) = c.app.unregister_shortcut(old)
    {
        eprintln!("headroom: global shortcut: releasing the previous one failed: {e}");
    }
    eprintln!(
        "headroom: global shortcut {}",
        new.as_ref().map_or("none".into(), |(_, s)| s.to_string())
    );
    *reg = new;
    Ok(())
}

/// At launch (first poll): registers the stored shortcut and logs a refusal.
pub(super) fn apply_stored() {
    let setting = match lock(&ctx().store).as_ref().map(Store::settings) {
        Some(Ok(s)) => s.popup_shortcut,
        Some(Err(e)) => return eprintln!("headroom: {e}"),
        None => PopupShortcut::Default,
    };
    if let Err(e) = wanted(&setting).and_then(|s| apply(s.as_ref())) {
        eprintln!("headroom: global shortcut {setting:?} not registered: {e}");
    }
}

/// The shortcut pressed: closes the open popup, else opens it under the tray item (Linux: the
/// screen corner, as a tray click).
fn toggle_popup(tx: &mut Tx) {
    let c = ctx();
    if c.app.is_visible() {
        eprintln!("headroom: global shortcut: close popup");
        tx.close_window();
    } else {
        eprintln!("headroom: global shortcut: open popup");
        open_popup(&c.app, tray_rect(), scale(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Requirement (owner 2026-12-06): the defaults are ⌘⇧U, Ctrl+Shift+U and Ctrl+Alt+U, each a
    // valid accelerator with a modifier; what Settings stores (`to_string`) parses back the same.
    #[test]
    fn defaults_parse_with_a_modifier_and_round_trip() {
        for a in [DEFAULT_MACOS, DEFAULT_WINDOWS, DEFAULT_LINUX] {
            let s: Shortcut = a.parse().unwrap_or_else(|e| panic!("{a}: {e}"));
            s.require_modifier().unwrap_or_else(|e| panic!("{a}: {e}"));
            assert_eq!(s.to_string().parse::<Shortcut>().as_ref(), Ok(&s), "{a}");
        }
        assert_eq!(wanted(&PopupShortcut::Off), Ok(None));
        assert!(matches!(
            wanted(&PopupShortcut::Custom("ctrl+nope".into())),
            Err(ShortcutError::InvalidAccelerator(_))
        ));
    }
}
