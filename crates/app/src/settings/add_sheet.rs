//! The Add account sheet: Found on this Mac, Sign in tiles, API keys and the Proxy Hub.

use super::*;

/// Providers with an API-key sign-in.
pub(crate) const API_KEY: [headroom_core::ProviderId; 3] = [
    headroom_core::ProviderId::OpenRouter,
    headroom_core::ProviderId::Ollama,
    headroom_core::ProviderId::Zai,
];

pub(super) fn add_sheet(s: &State, ink: &Ink) -> El {
    let heading = |t: &str| headroom::kit::section_header(t, ink);
    // Found on this Mac: the Detected Accounts the last read saw.
    let mut found = col().w_full().gap(space::TIGHT);
    let detected: Vec<&Row> = s
        .rows
        .iter()
        .filter(|r| r.record.source == AccountSource::Detected)
        .collect();
    if detected.is_empty() {
        found = found.child(hairline::label(
            "No logins found on this computer.",
            ty::SMALL,
            ink.muted,
        ));
    }
    for (i, r) in detected.iter().enumerate() {
        found = found.child(
            row()
                .key(format!("found-{i}"))
                .w_full()
                .min_h(32.0)
                .gap(space::ITEM)
                .items_center()
                .child(headroom::kit::provider_badge(r.record.provider, 14.0, ink.ink))
                .child(
                    col()
                        .grow(1.0)
                        .child(hairline::label(
                            super::accounts::shown_label(&r.record),
                            ty::BODY,
                            ink.ink,
                        ))
                        .child(hairline::label(
                            "read only, Headroom never refreshes it",
                            ty::SMALL,
                            ink.muted,
                        )),
                )
                .child(hairline::label(
                    if r.record.hidden { "Hidden" } else { "Added" },
                    ty::SMALL,
                    ink.muted,
                )),
        );
    }
    // Sign in: a 3-column grid of Providers.
    let mut grid = col().w_full().gap(space::ITEM);
    let mut line = row().w_full().gap(space::ITEM);
    let providers: Vec<headroom_core::ProviderId> = PROVIDERS
        .iter()
        .copied()
        .chain(crate::device_sign_in::ITEMS.iter().map(|(_, p)| *p))
        .filter(|p| {
            crate::SIGN_IN.contains(p)
                || API_KEY.contains(p)
                || *p == headroom_core::ProviderId::Devin
                || crate::device_sign_in::ITEMS.iter().any(|(_, q)| q == p)
        })
        .collect();
    for (i, p) in providers.iter().copied().enumerate() {
        if i > 0 && i % 3 == 0 {
            grid = grid.child(std::mem::replace(&mut line, row().w_full().gap(space::ITEM)));
        }
        line = line.child(
            row()
                .key(format!("signin-{}", p.key()))
                .w((SHEET_W - 40.0 - 2.0 * space::ITEM) / 3.0)
                .h(34.0)
                .px(12.0)
                .gap(space::ITEM)
                .radius(8.0)
                .fill(ink.raised)
                .border(1.0, ink.hair)
                .hover_fill(ink.btn)
                .press_fill(ink.btn_h)
                .help(match p {
                    headroom_core::ProviderId::Cursor => "Grok Build (formerly Cursor)".to_owned(),
                    _ => format!("Sign in to {}", p.name()),
                })
                .help_delay(headroom::kit::TOOLTIP_DELAY_SECS)
                .items_center()
                .role("button")
                .label(format!("Sign in to {}", p.name()))
                .child(headroom::kit::provider_badge(p, 14.0, ink.ink))
                .child(
                    hairline::label(p.short_name(), ty::BODY, ink.ink)
                        .single_line()
                        .truncate(),
                )
                .on_press(move |s: &mut State| {
                    if API_KEY.contains(&p) {
                        s.api_key = Some((p, TextEdit::new(""), None));
                    } else {
                        s.message = Some(format!("{}: finish signing in in your browser…", p.name()));
                        crate::sign_in(p);
                    }
                }),
        );
    }
    grid = grid.child(line);
    if let Some((p, edit, _)) = &s.api_key {
        grid = grid.child(
            row()
                .w_full()
                .gap(space::ITEM)
                .items_center()
                .child(hairline::label(format!("{} API key", p.name()), ty::SMALL, ink.muted))
                .child(field(edit, "api-key-field", 200.0, ink).secure().on_edit(
                    |s: &mut State| match &mut s.api_key {
                        Some((_, e, _)) => e,
                        None => unreachable!("the key field shows only while a Provider is chosen"),
                    },
                ))
                .child(primary("api-key-add", "Add", ink).on_press(|s: &mut State| {
                    if let Some((p, e, target)) = s.api_key.take() {
                        s.message = Some(format!("{}: checking the key…", p.name()));
                        crate::sign_in_api_key(p, headroom_core::Secret::new(e.text.clone()), target);
                    }
                })),
        );
    }
    // Proxy Hub: URL and management key on one line, then Connect.
    let mut hub = col().w_full().gap(space::ITEM).child(
        row()
            .w_full()
            .gap(space::ITEM)
            .items_center()
            .child(
                field(&s.hub_url, "hub-url", 196.0, ink)
                    .placeholder("http://127.0.0.1:8317", ink.faint)
                    .label("Proxy Hub URL")
                    .on_edit(|s: &mut State| &mut s.hub_url),
            )
            .child(
                field(&s.hub_key, "hub-key", 150.0, ink)
                    .placeholder("Management key", ink.faint)
                    .label("Management key")
                    .secure()
                    .on_edit(|s: &mut State| &mut s.hub_key),
            )
            .child(hairline::button_sm("hub-connect", "Connect", ink).on_press(connect_hub)),
    );
    if let Some(st) = &s.hub_status {
        hub = hub.child(hairline::label(st.clone(), ty::SMALL, ink.muted).key("hub-status"));
    }
    let done = headroom::kit::button(
        "sheet-done",
        "Done",
        headroom::kit::ButtonKind::Default,
        headroom::kit::ButtonSize::Regular,
        headroom::kit::Look::Rest,
        ink,
    )
    .on_press(close_sheet);
    // The 480 wide sheet: raised, radius 12, sheet shadow, 20 inset, Done bottom right.
    col()
        .key("add-sheet")
        .w(SHEET_W)
        .padding(20.0)
        .radius(12.0)
        .fill(ink.raised)
        .border(0.5, ink.hair)
        .shadow(20.0, 50.0, rune::Color::BLACK.alpha(0.4))
        .role("dialog")
        .label("Add account")
        // A modal sheet: Tab stays inside it, Escape closes it as Done does (docs/design.md).
        .modal(false, close_sheet)
        .child(hairline::label(
            "Add account",
            rune::tok::TextStyle::new(15.0, 600.0),
            ink.ink,
        ))
        .child(heading("Found on this Mac"))
        .child(found)
        .child(heading("Sign in"))
        .children(
            s.sign_in
                .as_ref()
                .map(|line| sign_in_box(&super::painted(s, line, super::accounts::privacy_on()), ink)),
        )
        .child(grid)
        .child(heading("Proxy Hub"))
        .child(hub)
        .child(row().w_full().pt(18.0).justify_end().child(done))
}

/// Done / Escape: closes the sheet.
fn close_sheet(s: &mut State) {
    s.sheet = false;
    s.api_key = None;
    s.message = None;
    s.sign_in = None;
    reload(s);
}

/// Width of the Add account sheet (docs/design.md).
const SHEET_W: f32 = 480.0;

pub(super) fn connect_hub(s: &mut State) {
    let url = s.hub_url.text.trim().to_owned();
    let key = headroom_core::Secret::new(s.hub_key.text.clone());
    s.hub_key = TextEdit::new("");
    s.hub_status = Some(format!("Connecting to {url}…"));
    // The hub request and the keychain write run on a worker, off the UI thread and without the
    // store lock; only the save takes it.
    std::thread::spawn(move || {
        use headroom_core::proxy_hub::{self, ConnectError};
        let result = proxy_hub::connect_then(
            &url,
            &key,
            &headroom_providers::DirectTransport::new(),
            &headroom::keychain::system_store(),
            |hub, listed| match lock(&ctx().store).as_ref() {
                Some(store) => proxy_hub::save(store, hub, listed),
                None => Err(ConnectError::Store("no state store".into())),
            },
        );
        let status = match result {
            Ok(listed) => {
                crate::settings_changed();
                format!("Connected: {} Accounts", listed.len())
            }
            Err(e) => format!("Couldn't connect: {e}"),
        };
        if let Some(h) = lock(&WINDOW).as_ref() {
            h.update(move |s, _| s.hub_status = Some(status));
        }
    });
}

// ---------------------------------------------------------------- Alerts

/// The running sign-in's line in the sheet: the device code to enter and where, or the browser
/// wait, or the outcome.
pub(super) fn sign_in_box(line: &str, ink: &Ink) -> El {
    match Some(line) {
        None => row(),
        Some(line) => row()
            .key("sheet-sign-in")
            .w_full()
            .px(12.0)
            .py(10.0)
            .radius(8.0)
            .fill(ink.btn)
            .child(hairline::label(line.to_owned(), ty::BODY, ink.ink)),
    }
}
