//! The "Update available" row (ADR 0005), shared by the popup footer and Settings → General.

use headroom_core::update::UpdateState;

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
}

/// The update row's buttons.
#[derive(Clone, Copy)]
pub struct UpdateActions {
    pub install: fn(),
    pub later: fn(),
    pub skip: fn(),
    pub notes: fn(),
}

/// The row for the lifecycle state; none when no update is offered.
pub fn update_view(state: &UpdateState) -> Option<UpdateView> {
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
    })
}

/// "Update available: 0.2.0" with Release notes, Install, Later and Skip this version.
pub fn update_el<S: 'static>(u: &UpdateView, ink: &Ink, a: &UpdateActions) -> El {
    let mut text = col()
        .grow(1.0)
        .gap(2.0)
        .child(label(format!("Update available: {}", u.version), ty::SMALL, ink.ink).key("update-title"));
    if let Some(s) = &u.status {
        text = text.child(label(s.clone(), ty::SMALL, ink.muted).key("update-status"));
    }
    let mut buttons = row().gap(6.0).items_center().wrap();
    if !u.busy {
        buttons = buttons.child(press::<S>(
            hairline::button_sm("update-notes", "Release notes", ink),
            a.notes,
        ));
        if u.can_install {
            buttons = buttons.child(press::<S>(button_primary("update-install", "Install", ink), a.install));
        }
        buttons = buttons
            .child(press::<S>(hairline::button_sm("update-later", "Later", ink), a.later))
            .child(press::<S>(
                hairline::button_sm("update-skip", "Skip this version", ink),
                a.skip,
            ));
    }
    col().key("update-row").w_full().gap(6.0).child(text).child(buttons)
}

#[cfg(test)]
mod update_tests {
    use headroom_core::update::{Blocker, Offer, UpdateState, Version};

    use super::update_view;

    fn offer(blocker: Option<Blocker>) -> Offer {
        Offer {
            version: Version::parse("0.2.0").expect("version"),
            notes_url: "n".into(),
            files: None,
            blocker,
        }
    }

    // Requirement (ADR 0005): a placeholder key shows the update but no Install; busy states show no buttons.
    #[test]
    fn install_only_for_unblocked_idle_offers() {
        let v = |s: UpdateState| update_view(&s).map(|u| (u.can_install, u.busy));
        assert_eq!(v(UpdateState::Available(offer(None))), Some((true, false)));
        assert_eq!(
            v(UpdateState::Available(offer(Some(Blocker::PlaceholderKey)))),
            Some((false, false))
        );
        assert_eq!(v(UpdateState::Downloading(offer(None))), Some((false, true)));
        assert_eq!(v(UpdateState::Idle), None);
        assert_eq!(v(UpdateState::Checking), None);
    }
}
