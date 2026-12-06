//! The "Update available" row (ADR 0005), shared by the popup footer and Settings → General.

use headroom_core::update::{Gen, UpdateState, Updater};

use super::*;

/// What the update row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateView {
    pub version: String,
    /// Progress, a failure, or why Install is not offered.
    pub status: Option<String>,
    pub can_install: bool,
    /// Download, verification or install running: no buttons.
    pub busy: bool,
    /// The lifecycle generation this row was drawn for: its buttons act on this offer only.
    pub generation: Gen,
}

/// The update row's buttons.
#[derive(Clone, Copy)]
pub struct UpdateActions {
    pub install: fn(Gen),
    pub later: fn(Gen),
    pub skip: fn(Gen),
    pub notes: fn(Gen),
}

/// The row for the lifecycle state; none when no update is offered.
pub fn update_view(u: &Updater) -> Option<UpdateView> {
    let state = u.phase();
    let o = state.shown_offer()?;
    let blocked = o.blocker.map(|b| b.note().to_owned());
    let (status, busy) = match state {
        UpdateState::Downloading(_) => (Some("Downloading…".to_owned()), true),
        UpdateState::Verifying(_) => (Some("Verifying the signature…".to_owned()), true),
        UpdateState::Ready(_) | UpdateState::Installing(_) => (Some("Installing, Headroom restarts…".to_owned()), true),
        UpdateState::Failed { reason, .. } => (Some(format!("Not installed: {reason}")), false),
        _ => (blocked, false),
    };
    Some(UpdateView {
        version: o.version.to_string(),
        status,
        can_install: o.blocker.is_none() && !busy,
        busy,
        generation: u.generation(),
    })
}

fn press_gen<S: 'static>(el: El, f: fn(Gen), g: Gen) -> El {
    el.on_press_tx(move |_: &mut S, _: &mut Tx| f(g))
}

/// "Update available: 0.2.0" with Release notes, Install, Later and Skip this version.
pub fn update_el<S: 'static>(u: &UpdateView, ink: &Ink, a: &UpdateActions) -> El {
    let mut text = col()
        .grow(1.0)
        .gap(2.0)
        .child(label(format!("Update available: {}", u.version), ty::SMALL, ink.ink).key("update-title"));
    if let Some(s) = &u.status {
        text = text.child(label(s.clone(), ty::SMALL, ink.muted).key("update-status").wrap());
    }
    let mut buttons = row().gap(6.0).items_center().wrap();
    if !u.busy {
        let g = u.generation;
        buttons = buttons.child(press_gen::<S>(
            hairline::button_sm("update-notes", "Release notes", ink),
            a.notes,
            g,
        ));
        if u.can_install {
            buttons = buttons.child(press_gen::<S>(
                button_primary("update-install", "Install", ink),
                a.install,
                g,
            ));
        }
        buttons = buttons
            .child(press_gen::<S>(
                hairline::button_sm("update-later", "Later", ink),
                a.later,
                g,
            ))
            .child(press_gen::<S>(
                hairline::button_sm("update-skip", "Skip this version", ink),
                a.skip,
                g,
            ));
    }
    col().key("update-row").w_full().gap(6.0).child(text).child(buttons)
}

#[cfg(test)]
mod update_tests {
    use headroom_core::update::{Blocker, Channel, Effect, Event, Offer, Updater, Version};

    use super::update_view;

    fn offered(blocker: Option<Blocker>) -> Updater {
        let mut u = Updater::new(Channel::Stable, None, true);
        let Some(Effect::StartCheck { generation, .. }) = u.step(Event::Check).first().cloned() else {
            panic!()
        };
        let o = Offer {
            version: Version::parse("0.2.0").expect("version"),
            notes_url: "n".into(),
            files: None,
            blocker,
        };
        u.step(Event::Checked {
            generation,
            result: Ok(Some(o)),
        });
        u
    }

    // Requirement (ADR 0005): a placeholder key shows the update but no Install; busy states show no buttons; the
    // row carries the generation it was drawn for.
    #[test]
    fn install_only_for_unblocked_idle_offers() {
        let v = |u: &Updater| update_view(u).map(|r| (r.can_install, r.busy, r.generation == u.generation()));
        let mut u = offered(None);
        assert_eq!(v(&u), Some((true, false, true)));
        assert_eq!(v(&offered(Some(Blocker::PlaceholderKey))), Some((false, false, true)));
        u.step(Event::Install(u.generation()));
        assert_eq!(v(&u), Some((false, true, true)));
        assert_eq!(v(&Updater::new(Channel::Stable, None, true)), None);
    }
}
