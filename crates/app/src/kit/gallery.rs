//! The kit gallery: every primitive in every state, light beside dark. Rendered offscreen by
//! `cargo run -p headroom --example kit_gallery -- --snap <png>` (no window opens).

use headroom_core::{AlertThresholds, ProviderId};
use rune::{El, col, row, text};

use super::controls::*;
use super::icons::{UiIcon, glyph};
use super::logos::provider_badge;
use crate::hairline::{self, Ink, Limit, ty};

/// Every Provider, for the gallery and the mark test.
pub const PROVIDERS: [ProviderId; 12] = [
    ProviderId::Claude,
    ProviderId::Codex,
    ProviderId::Copilot,
    ProviderId::Cursor,
    ProviderId::Grok,
    ProviderId::Ollama,
    ProviderId::OpenRouter,
    ProviderId::Zai,
    ProviderId::Amp,
    ProviderId::Muse,
    ProviderId::OpenCode,
    ProviderId::Devin,
];

/// Width of one state column.
const CELL: f32 = 112.0;

fn line(label: &str, ink: &Ink, items: Vec<El>) -> El {
    let mut r = row().gap(12.0).items_center().min_h(34.0);
    r = r.child(
        text(label.to_owned())
            .font(ty::SMALL)
            .color(ink.muted)
            .w(96.0)
            .single_line(),
    );
    for i in items {
        r = r.child(i);
    }
    r
}

fn looks(f: impl Fn(Look) -> El) -> Vec<El> {
    Look::ALL.iter().map(|l| row().w(CELL).child(f(*l))).collect()
}

/// One half of the gallery in one appearance.
pub fn sheet(dark: bool) -> El {
    let ink = Ink::of(dark);
    let k = if dark { "d" } else { "l" };
    let ink = &ink;
    let heads = line(
        "",
        ink,
        Look::ALL
            .iter()
            .map(|l| text(l.name()).font(ty::MICRO).color(ink.muted).w(CELL))
            .collect(),
    );
    let limit = |label: &str, p: f64| Limit {
        window_id: label.to_owned(),
        pinned: false,
        label: label.to_owned(),
        percent: Some(p),
        elapsed: Some(0.55),
        reset: Some("Thu 09:00".to_owned()),
        pace: None,
        stale: false,
        thresholds: AlertThresholds::DEFAULT,
        amount: None,
        amount_tip: None,
        reset_tip: None,
        targets: None,
    };
    col()
        .w(720.0)
        .padding(24.0)
        .gap(6.0)
        .fill(ink.bg)
        .child(
            text(if dark { "Dark" } else { "Light" })
                .font(ty::WINDOW_SUMMARY)
                .color(ink.ink),
        )
        .child(heads)
        .child(line(
            "Primary",
            ink,
            looks(|l| {
                button(
                    &format!("{k}p{l:?}"),
                    "Add account",
                    ButtonKind::Primary,
                    ButtonSize::Regular,
                    l,
                    ink,
                )
            }),
        ))
        .child(line(
            "Default",
            ink,
            looks(|l| {
                button(
                    &format!("{k}b{l:?}"),
                    "Rename",
                    ButtonKind::Default,
                    ButtonSize::Regular,
                    l,
                    ink,
                )
            }),
        ))
        .child(line(
            "Small",
            ink,
            looks(|l| {
                button(
                    &format!("{k}s{l:?}"),
                    "Use credit",
                    ButtonKind::Default,
                    ButtonSize::Small,
                    l,
                    ink,
                )
            }),
        ))
        .child(line(
            "Ghost",
            ink,
            looks(|l| {
                button(
                    &format!("{k}g{l:?}"),
                    "Cancel",
                    ButtonKind::Ghost,
                    ButtonSize::Regular,
                    l,
                    ink,
                )
            }),
        ))
        .child(line(
            "Icon",
            ink,
            looks(|l| icon_button(&format!("{k}i{l:?}"), UiIcon::Refresh, "Refresh now", l, ink)),
        ))
        .child(line(
            "Chip",
            ink,
            looks(|l| {
                chip(
                    &format!("{k}c{l:?}"),
                    Some(provider_badge(ProviderId::Claude, 14.0, ink.ink)),
                    "Claude",
                    false,
                    l,
                    ink,
                )
            }),
        ))
        .child(line(
            "Chip pinned",
            ink,
            looks(|l| {
                chip(
                    &format!("{k}C{l:?}"),
                    Some(provider_badge(ProviderId::Codex, 14.0, ink.ink)),
                    "Codex",
                    true,
                    l,
                    ink,
                )
            }),
        ))
        .child(line(
            "Switch on",
            ink,
            looks(|l| {
                row()
                    .w(84.0)
                    .child(switch(&format!("{k}w{l:?}"), "Notify", true, l, ink))
            }),
        ))
        .child(line(
            "Switch off",
            ink,
            looks(|l| {
                row()
                    .w(84.0)
                    .child(switch(&format!("{k}W{l:?}"), "Notify", false, l, ink))
            }),
        ))
        .child(line(
            "Stepper",
            ink,
            looks(|l| stepper(&format!("{k}t{l:?}"), "80%", l, ink, |_, e| e)),
        ))
        .child(line(
            "Field",
            ink,
            looks(|l| {
                field_shell(
                    &format!("{k}f{l:?}"),
                    text("http://127…").font(ty::BODY).color(ink.ink),
                    84.0,
                    l,
                    ink,
                )
            }),
        ))
        .child(line(
            "Select",
            ink,
            looks(|l| select(&format!("{k}x{l:?}"), "3 days", l, ink)),
        ))
        .child(line(
            "Tab",
            ink,
            looks(|l| tab_item(&format!("{k}T{l:?}"), UiIcon::Accounts, "Accounts", false, l, ink)),
        ))
        .child(line(
            "Segmented",
            ink,
            vec![
                segmented(
                    &format!("{k}g1"),
                    &["System", "Light", "Dark"],
                    0,
                    Look::Rest,
                    ink,
                    |_, e| e,
                ),
                segmented(
                    &format!("{k}g2"),
                    &["System", "Light", "Dark"],
                    0,
                    Look::Hover,
                    ink,
                    |_, e| e,
                ),
                segmented(
                    &format!("{k}g3"),
                    &["1m", "5m", "15m"],
                    1,
                    Look::Disabled,
                    ink,
                    |_, e| e,
                ),
            ],
        ))
        .child(line(
            "Tab bar",
            ink,
            vec![
                tab_item(&format!("{k}ta"), UiIcon::Accounts, "Accounts", true, Look::Rest, ink),
                tab_item(&format!("{k}tb"), UiIcon::Alerts, "Alerts", false, Look::Rest, ink),
                tab_item(&format!("{k}tc"), UiIcon::General, "General", false, Look::Rest, ink),
            ],
        ))
        .child(line(
            "Badge",
            ink,
            vec![badge("Signed in", ink), badge("Detected", ink), badge("Proxy Hub", ink)],
        ))
        .child(line("Tooltip", ink, vec![tooltip("Grok Build (formerly Cursor)", ink)]))
        .child(line(
            "Menu",
            ink,
            vec![
                menu(
                    &format!("{k}m"),
                    &[
                        MenuItem {
                            label: "1 day before",
                            checked: false,
                            destructive: false,
                            highlighted: false,
                        },
                        MenuItem {
                            label: "3 days before",
                            checked: true,
                            destructive: false,
                            highlighted: true,
                        },
                        MenuItem {
                            label: "Off",
                            checked: false,
                            destructive: false,
                            highlighted: false,
                        },
                    ],
                    ink,
                    |_, e| e,
                ),
                menu(
                    &format!("{k}M"),
                    &[
                        MenuItem {
                            label: "Rename",
                            checked: false,
                            destructive: false,
                            highlighted: false,
                        },
                        MenuItem {
                            label: "Hide",
                            checked: false,
                            destructive: false,
                            highlighted: false,
                        },
                        MenuItem {
                            label: "Remove",
                            checked: false,
                            destructive: true,
                            highlighted: false,
                        },
                    ],
                    ink,
                    |_, e| e,
                ),
            ],
        ))
        .child(section_header("Section header", ink))
        .child(line(
            "Limit rows",
            ink,
            vec![
                col()
                    .w(440.0)
                    .child(hairline::limit_row(&format!("{k}r1"), &limit("Session", 41.0), ink))
                    .child(hairline::limit_row(&format!("{k}r2"), &limit("Weekly", 86.0), ink))
                    .child(hairline::limit_row(&format!("{k}r3"), &limit("Opus weekly", 97.0), ink)),
            ],
        ))
        .child(line(
            "Providers",
            ink,
            PROVIDERS.iter().map(|p| provider_badge(*p, 16.0, ink.ink)).collect(),
        ))
        .child(line(
            "Icons",
            ink,
            UiIcon::ALL.iter().map(|i| glyph(*i, 16.0, ink.ink)).collect(),
        ))
}

/// Light beside dark.
pub fn view() -> El {
    row().child(sheet(false)).child(sheet(true))
}
