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

/// Why the stored shortcut is not registered since launch (Settings shows it until a change
/// succeeds): the stored chord and the OS's reason.
static STARTUP_FAILURE: Mutex<Option<String>> = Mutex::new(None);

/// The launch refusal Settings shows while no change has succeeded since.
pub(super) fn startup_failure() -> Option<String> {
    lock(&STARTUP_FAILURE).clone()
}

/// Replaces the registration in `reg` with `next` (None: none). The new chord is registered before
/// the old one is released, so a refused chord keeps the old one; when the old one cannot be
/// released, the new one is released again and the old one stays (Rune keeps its handler too).
fn swap<Id: Clone, E: std::fmt::Display>(
    reg: &mut Option<(Id, Shortcut)>,
    next: Option<&Shortcut>,
    register: impl FnOnce(Shortcut) -> Result<Id, E>,
    mut unregister: impl FnMut(Id) -> Result<(), E>,
) -> Result<(), E> {
    if reg.as_ref().map(|(_, s)| s) == next {
        return Ok(());
    }
    let new = match next {
        Some(s) => Some((register(s.clone())?, s.clone())),
        None => None,
    };
    if let Some((old, _)) = reg.as_ref()
        && let Err(e) = unregister(old.clone())
    {
        if let Some((id, s)) = new
            && let Err(e2) = unregister(id)
        {
            eprintln!("headroom: global shortcut: rolling back {s} failed: {e2}");
        }
        return Err(e);
    }
    *reg = new;
    Ok(())
}

/// Registers `next` (None: none), see [`swap`]. Runs on the UI thread (the Settings window,
/// first poll). Success ends a launch refusal.
pub(super) fn apply(next: Option<&Shortcut>) -> Result<(), ShortcutError> {
    let c = ctx();
    let mut reg = lock(&REGISTERED);
    swap(
        &mut reg,
        next,
        |s| c.app.register_shortcut(s, |_, tx| toggle_popup(tx)),
        |id| c.app.unregister_shortcut(id),
    )?;
    *lock(&STARTUP_FAILURE) = None;
    eprintln!(
        "headroom: global shortcut {}",
        reg.as_ref().map_or("none".into(), |(_, s)| s.to_string())
    );
    Ok(())
}

/// What Settings says about a stored shortcut the OS refused at launch.
fn refusal(setting: &PopupShortcut, e: &ShortcutError) -> String {
    let chord = match setting {
        PopupShortcut::Off => "none".to_owned(),
        PopupShortcut::Default => default_accelerator().to_owned(),
        PopupShortcut::Custom(a) => a.clone(),
    };
    format!("{chord} could not be registered ({e}). Record a shortcut to try again, or Clear.")
}

/// At launch (first poll): registers the stored shortcut; a refusal is kept for Settings.
pub(super) fn apply_stored() {
    let setting = match lock(&ctx().store).as_ref().map(Store::settings) {
        Some(Ok(s)) => s.popup_shortcut,
        Some(Err(e)) => return eprintln!("headroom: {e}"),
        None => PopupShortcut::Default,
    };
    if let Err(e) = wanted(&setting).and_then(|s| apply(s.as_ref())) {
        eprintln!("headroom: global shortcut {setting:?} not registered: {e}");
        *lock(&STARTUP_FAILURE) = Some(refusal(&setting, &e));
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
        // Wayland: the compositor's token for this activation lets the popup take focus.
        open_popup(&c.app, tray_rect(), scale(), tx.activation_token().map(str::to_owned));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A fake OS registrar: ids it holds, chords it refuses, and whether release fails.
    #[derive(Default)]
    struct Fake {
        held: RefCell<Vec<u32>>,
        next: RefCell<u32>,
        refuse: Vec<String>,
        release_fails: bool,
    }

    impl Fake {
        fn swap(&self, reg: &mut Option<(u32, Shortcut)>, next: Option<&str>) -> Result<(), String> {
            let next: Option<Shortcut> = next.map(|a| a.parse().expect("chord"));
            swap(
                reg,
                next.as_ref(),
                |s| {
                    if self.refuse.contains(&s.to_string()) {
                        return Err("conflict".to_owned());
                    }
                    *self.next.borrow_mut() += 1;
                    let id = *self.next.borrow();
                    self.held.borrow_mut().push(id);
                    Ok(id)
                },
                |id| {
                    let mut held = self.held.borrow_mut();
                    // The first-registered id is the old one; a failing release keeps it.
                    if self.release_fails && held.first() == Some(&id) {
                        return Err("release failed".to_owned());
                    }
                    held.retain(|h| *h != id);
                    Ok(())
                },
            )
        }
    }

    // Requirement (review chunk B P1 hotkey.rs:79): a chord refused at launch registers nothing
    // and says so; the refusal text names the chord and how to retry or clear.
    #[test]
    fn a_launch_conflict_registers_nothing_and_is_reported() {
        let chord: Shortcut = DEFAULT_MACOS.parse().expect("chord");
        let fake = Fake {
            refuse: vec![chord.to_string()],
            ..Fake::default()
        };
        let mut reg = None;
        assert!(fake.swap(&mut reg, Some(DEFAULT_MACOS)).is_err());
        assert!(reg.is_none() && fake.held.borrow().is_empty());
        let text = refusal(&PopupShortcut::Custom("super+shift+u".into()), &ShortcutError::Conflict);
        assert!(text.starts_with("super+shift+u could not be registered"), "{text}");
    }

    // Requirement (review chunk B P2 hotkey.rs:58): when the old chord cannot be released, a
    // change or Clear fails and the old registration stays, with the new one released again.
    #[test]
    fn a_failed_release_keeps_the_old_registration() {
        let fake = Fake {
            release_fails: true,
            ..Fake::default()
        };
        let mut reg = None;
        fake.swap(&mut reg, Some("ctrl+alt+u")).expect("first registration");
        let before = reg.clone();
        assert!(
            fake.swap(&mut reg, Some("ctrl+alt+k")).is_err(),
            "change reported success"
        );
        assert_eq!(reg, before);
        assert_eq!(*fake.held.borrow(), vec![1], "the new chord was not released again");
        assert!(fake.swap(&mut reg, None).is_err(), "Clear reported success");
        assert_eq!(reg, before);
    }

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
