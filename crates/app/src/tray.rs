//! Tray items: which ones exist (settings), their titles and icon, and building them on the UI thread.

use super::*;

/// Sets every tray item's title from `shown` (the Snapshot without hidden Accounts) and returns
/// when to draw them again: one second after the next Window Reset, when the tightest window can
/// change with no new reading.
pub(super) fn set_tray_titles(shown: &Snapshot) -> Option<Instant> {
    let at = now();
    for (target, tray) in lock(&ctx().trays).iter() {
        let title = tray_title(*target, shown, at);
        eprintln!("headroom: tray {target:?} title {title}");
        tray.set_title(title);
    }
    refresh::next_reset_after(&shown.accounts, at)
        .map(|reset| Instant::now() + Duration::from_secs(u64::try_from(reset.0 - at.0).unwrap_or(0) + 1))
}

/// The tray text for one item: the tightest Usage Window's percent used among the shown Accounts
/// it covers.
pub(super) fn tray_title(target: TrayTarget, shown: &Snapshot, now: UnixTime) -> String {
    let accounts = shown.accounts.iter().filter(|a| match target {
        TrayTarget::Provider(p) => a.provider == p,
        TrayTarget::Tightest => true,
    });
    refresh::tray_text(refresh::tightest(accounts, now).map(|(_, w)| w))
}

/// Placeholder art: a 44×44 ring, a macOS template image.
pub(super) fn tray_icon() -> TrayIcon {
    const SIZE: u32 = 44;
    let c = (SIZE as f32 - 1.0) * 0.5;
    let mut px = vec![0u8; (SIZE * SIZE * 4) as usize];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
            let a = ((2.0 - (d - 14.0).abs()).clamp(0.0, 1.0) * 255.0).round() as u8;
            let i = ((y * SIZE + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&[0, 0, 0, a]);
        }
    }
    TrayIcon::rgba(SIZE, SIZE, px).template(true)
}

/// The tray items for the settings: one per pinned Provider (the first 2 Providers added unless
/// chosen), or one Tightest limit item.
pub(super) fn tray_targets(settings: &headroom_core::Settings, store: Option<&Store>) -> Vec<TrayTarget> {
    match settings.tray_mode {
        TrayMode::TightestLimit => vec![TrayTarget::Tightest],
        TrayMode::PinnedProviders => {
            // A Provider whose Accounts are all hidden has nothing to show in the tray.
            let added = store
                .map(|s| {
                    let shown: Vec<ProviderId> = s
                        .accounts()
                        .map(|a| a.into_iter().filter(|a| !a.hidden).map(|a| a.provider).collect())
                        .unwrap_or_else(|e| {
                            eprintln!("headroom: {e}");
                            Vec::new()
                        });
                    let mut added = s.providers_in_added_order().unwrap_or_else(|e| {
                        eprintln!("headroom: {e}");
                        Vec::new()
                    });
                    added.retain(|p| shown.contains(p));
                    added
                })
                .unwrap_or_default();
            let pinned = settings.pinned.resolve(&added);
            // No Account yet: one meter item, empty (docs/design.md, Tray).
            if pinned.is_empty() {
                return vec![TrayTarget::Tightest];
            }
            pinned.into_iter().map(TrayTarget::Provider).collect()
        }
    }
}

/// The primary display scale, read once at launch.
pub(super) static SCALE: OnceLock<f32> = OnceLock::new();

pub(super) fn scale() -> f32 {
    SCALE.get().copied().unwrap_or(1.0)
}

/// Creates one tray item per target (Pinned providers or Tightest limit), replacing any shown.
pub(super) fn build_trays(targets: Vec<TrayTarget>, _ui: ui_thread::UiThread) {
    lock(&ctx().trays).clear();
    for (i, target) in targets.into_iter().enumerate() {
        let id = match target {
            TrayTarget::Provider(p) => format!("{BUNDLE_ID}.{}", p.key()),
            TrayTarget::Tightest => format!("{BUNDLE_ID}.tightest"),
        };
        let spec = TraySpec::new(id, "Headroom", tray_icon())
            .tooltip(match target {
                TrayTarget::Provider(p) => format!("Headroom · {}", p.name()),
                TrayTarget::Tightest => "Headroom · tightest limit".into(),
            })
            .menu(
                [
                    TrayItem::action("open", "Open Headroom"),
                    TrayItem::action("dashboard", "Open Dashboard"),
                    TrayItem::action("settings", "Settings…"),
                    TrayItem::action("refresh", "Refresh now"),
                    TrayItem::Separator,
                    TrayItem::action("quit", "Quit"),
                ]
                .into_iter()
                .collect(),
            );
        let tray = Tray::new(spec, move |event| {
            let c = ctx();
            match event {
                TrayEvent::Menu(id) if id == "quit" => c.app.quit(),
                TrayEvent::Menu(id) if id == "refresh" => start_round(Trigger::RefreshNow),
                TrayEvent::Menu(id) if id == "dashboard" => open_dashboard(),
                TrayEvent::Menu(id) if id == "settings" => open_settings(),
                TrayEvent::Activate { token } => {
                    let rect = lock(&c.trays).get(i).and_then(|(_, t)| t.rect());
                    open_popup(&c.app, rect, scale(), token);
                }
                TrayEvent::Menu(_) => {
                    let rect = lock(&c.trays).get(i).and_then(|(_, t)| t.rect());
                    open_popup(&c.app, rect, scale(), None);
                }
                _ => {}
            }
        });
        match tray {
            Ok(tray) => {
                eprintln!("headroom: tray item {target:?} shown, rect {:?}", tray.rect());
                // Until the first read: no fresh reading (docs/design.md, First fetch).
                tray.set_title("–");
                lock(&ctx().trays).push((target, tray));
            }
            Err(e) => eprintln!("headroom: tray unavailable: {e}"),
        }
    }
}

/// Rebuilds the tray items when the settings or the stored Accounts call for other ones (tray
/// mode, pinned Providers, an Account added, removed or hidden). Runs on the UI thread.
pub(super) fn sync_trays(ui: ui_thread::UiThread) {
    let c = ctx();
    let targets = {
        let store = lock(&c.store);
        let settings = match store.as_ref().map(Store::settings) {
            Some(Ok(s)) => s,
            Some(Err(e)) => return eprintln!("headroom: {e}"),
            None => return,
        };
        tray_targets(&settings, store.as_ref())
    };
    let shown: Vec<TrayTarget> = lock(&c.trays).iter().map(|(t, _)| *t).collect();
    if shown != targets {
        eprintln!("headroom: tray items {targets:?}");
        build_trays(targets, ui);
    }
}
