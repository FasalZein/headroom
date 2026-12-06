//! The tray item: one item whose title is the Pinned Accounts' percentages (or the tightest limit),
//! its icon, and building it on the UI thread.

use super::*;

/// Sets the tray item's title from `shown` (the Snapshot without hidden Accounts) and the Pinned
/// Accounts, and returns when to draw it again: one second after the next Window Reset, when a
/// percentage can change with no new reading.
pub(super) fn set_tray_titles(shown: &Snapshot, pinned: &[AccountId]) -> Option<Instant> {
    let at = now();
    let title = tray_title(pinned, shown, at);
    if let Some(tray) = lock(&ctx().tray).as_ref() {
        eprintln!("headroom: tray title {title}");
        tray.set_title(title.clone());
        // Windows shows no tray title: the first percentage is drawn into the icon instead.
        if cfg!(windows) {
            let first = title.split_whitespace().next().unwrap_or("–");
            if let Err(e) = tray.set_icon(percent_icon(first)) {
                eprintln!("headroom: tray icon for {first}: {e}");
            }
        }
    }
    refresh::next_reset_after(&shown.accounts, at)
        .map(|reset| Instant::now() + Duration::from_secs(u64::try_from(reset.0 - at.0).unwrap_or(0) + 1))
}

/// The tray title (docs/design.md, Tray): each shown Pinned Account's tightest Usage Window percent
/// in pin order, two spaces apart (`67%  28%`); with no shown Pinned Account, the tightest percent
/// across every shown Account. `–` stands for an Account (or the tray) with no fresh reading.
pub(super) fn tray_title(pinned: &[AccountId], shown: &Snapshot, now: UnixTime) -> String {
    let parts: Vec<String> = pinned
        .iter()
        .filter_map(|id| shown.accounts.iter().find(|a| a.id == id.as_str()))
        .map(|a| refresh::tray_text(refresh::tightest([a], now).map(|(_, w)| w)))
        .collect();
    if parts.is_empty() {
        refresh::tray_text(refresh::tightest(&shown.accounts, now).map(|(_, w)| w))
    } else {
        parts.join("  ")
    }
}

/// The tray image. macOS: none to see (a 1 pt wide transparent image; Rune needs one), the title
/// is the whole item. Linux and Windows: the glyph (assets/icon/tray.svg), as a status notifier
/// host may not show a title and Windows has none.
pub(super) fn tray_icon() -> TrayIcon {
    if cfg!(target_os = "macos") {
        return TrayIcon::rgba(1, 1, vec![0; 4]).point_size(1.0, 18.0).template(true);
    }
    const X1: &[u8] = include_bytes!("../../../assets/icon/tray-18.png");
    const X2: &[u8] = include_bytes!("../../../assets/icon/tray-36.png");
    let decode = |png| TrayIcon::from_png(png).expect("the committed tray glyph PNGs decode");
    decode(X1)
        .with_representation(decode(X2))
        .point_size(18.0, 18.0)
        .template(true)
}

/// A 3 × 5 pixel font for the Windows icon: one row of 3 bits per line, top first.
fn glyph(c: char) -> Option<[u8; 5]> {
    Some(match c {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        '–' | '-' => [0b000, 0b000, 0b111, 0b000, 0b000],
        _ => return None,
    })
}

/// Side of the Windows tray icon in pixels.
const ICON_PX: u32 = 32;

/// The pixels of a percentage (`67%`, `100%`, `–`) drawn white on a neutral 32 × 32 square, without
/// the % sign: each 3 × 5 glyph scaled 3 times, one pixel apart, centred. RGBA,
/// row-major.
fn percent_pixels(text: &str) -> Vec<u8> {
    const SCALE: u32 = 3;
    let glyphs: Vec<[u8; 5]> = text.chars().filter_map(glyph).collect();
    let n = glyphs.len() as u32;
    // One pixel between glyphs, so "100" (29 px) fits.
    let width = (n * (3 * SCALE + 1)).saturating_sub(1);
    let x0 = ICON_PX.saturating_sub(width) / 2;
    let y0 = (ICON_PX - 5 * SCALE) / 2;
    // The neutral state colour #4b5563 behind the digits (docs/design.md, Tray: Windows).
    let mut px = [0x4b, 0x55, 0x63, 0xff].repeat((ICON_PX * ICON_PX) as usize);
    for (i, g) in glyphs.iter().enumerate() {
        for (row, bits) in g.iter().enumerate() {
            for col in 0..3u32 {
                if bits & (0b100 >> col) == 0 {
                    continue;
                }
                for dy in 0..SCALE {
                    for dx in 0..SCALE {
                        let x = x0 + i as u32 * (3 * SCALE + 1) + col * SCALE + dx;
                        let y = y0 + row as u32 * SCALE + dy;
                        if x < ICON_PX && y < ICON_PX {
                            let at = ((y * ICON_PX + x) * 4) as usize;
                            px[at..at + 4].copy_from_slice(&[255, 255, 255, 255]);
                        }
                    }
                }
            }
        }
    }
    px
}

/// The Windows tray icon for a percentage: `percent_pixels` as an image.
fn percent_icon(text: &str) -> TrayIcon {
    TrayIcon::rgba(ICON_PX, ICON_PX, percent_pixels(text))
}

/// The primary display scale, read once at launch.
pub(super) static SCALE: OnceLock<f32> = OnceLock::new();

pub(super) fn scale() -> f32 {
    SCALE.get().copied().unwrap_or(1.0)
}

/// Creates the tray item, replacing any shown.
pub(super) fn build_tray(_ui: ui_thread::UiThread) {
    *lock(&ctx().tray) = None;
    let spec = TraySpec::new(format!("{BUNDLE_ID}.tray"), "Headroom", tray_icon())
        .tooltip("Headroom")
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
            TrayEvent::Activate { token } => open_popup(&c.app, tray_rect(), scale(), token),
            TrayEvent::Menu(_) => open_popup(&c.app, tray_rect(), scale(), None),
            _ => {}
        }
    });
    match tray {
        Ok(tray) => {
            eprintln!("headroom: tray item shown, rect {:?}", tray.rect());
            // Until the first read: no fresh reading (docs/design.md, First fetch).
            tray.set_title("–");
            if cfg!(windows)
                && let Err(e) = tray.set_icon(percent_icon("–"))
            {
                eprintln!("headroom: tray icon: {e}");
            }
            *lock(&ctx().tray) = Some(tray);
        }
        Err(e) => eprintln!("headroom: tray unavailable: {e}"),
    }
}

/// The tray item's screen rectangle, where the platform reports one (not Linux).
pub(super) fn tray_rect() -> Option<[i32; 4]> {
    lock(&ctx().tray).as_ref().and_then(Tray::rect)
}

/// Shows `title` in the tray item (a device code while a sign-in waits; empty clears it).
pub(super) fn show_in_tray(title: &str) {
    if let Some(t) = lock(&ctx().tray).as_ref() {
        t.set_title(title);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use headroom_core::{AccountSnapshot, AccountStatus, Percent, UsageReport, UsageWindow};
    use hegel::generators as gs;

    /// An Account whose windows have these percents; None is a window whose Window Reset passed.
    fn account(i: usize, percents: &[Option<f64>]) -> AccountSnapshot {
        AccountSnapshot {
            id: format!("codex:a{i}"),
            provider: ProviderId::Codex,
            source: AccountSource::Detected,
            label: format!("a{i}"),
            status: AccountStatus::Ok(UsageReport {
                subscription: None,
                windows: percents
                    .iter()
                    .enumerate()
                    .map(|(j, p)| UsageWindow {
                        id: format!("w{j}"),
                        label: format!("w{j}"),
                        percent_used: Percent::clamped(p.unwrap_or(50.0)).expect("finite"),
                        resets_at: Some(UnixTime(if p.is_some() { 2_000 } else { 500 })),
                        duration_secs: None,
                    })
                    .collect(),
                balances: Vec::new(),
                reset_credits: None,
            }),
        }
    }

    /// The oracle's text for a set of current percents: the highest, rounded, or – for none.
    fn text(percents: impl Iterator<Item = f64>) -> String {
        percents
            .fold(None, |m: Option<f64>, p| Some(m.map_or(p, |m| m.max(p))))
            .map_or("–".into(), |p| format!("{}%", p.round()))
    }

    // Requirement (owner 2026-12-06, docs/design.md Tray): the one tray item shows each shown Pinned
    // Account's tightest percent in pin order, two spaces apart; Pinned Accounts not shown (hidden,
    // removed) are left out; with none left, the tightest percent across every shown Account;
    // "–" for no fresh reading. Oracle: max of each Account's current percents.
    #[hegel::test(test_cases = 300)]
    fn title_is_pinned_percents_in_pin_order_else_tightest(tc: hegel::TestCase) {
        let n = tc.draw(gs::integers::<usize>().max_value(5));
        let readings: Vec<Vec<Option<f64>>> = (0..n)
            .map(|_| {
                let k = tc.draw(gs::integers::<usize>().max_value(3));
                (0..k)
                    .map(|_| {
                        tc.draw(gs::booleans())
                            .then(|| tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0)))
                    })
                    .collect()
            })
            .collect();
        let shown = Snapshot {
            taken_at: UnixTime(1_000),
            accounts: readings.iter().enumerate().map(|(i, r)| account(i, r)).collect(),
        };
        // Pins may name Accounts not in the Snapshot (hidden or removed): ids up to 7, distinct.
        let mut pins: Vec<usize> = Vec::new();
        for _ in 0..tc.draw(gs::integers::<usize>().max_value(3)) {
            let i = tc.draw(gs::integers::<usize>().max_value(7));
            if !pins.contains(&i) {
                pins.push(i);
            }
        }
        let pinned: Vec<AccountId> = pins.iter().map(|i| AccountId::new(format!("codex:a{i}"))).collect();
        let current = |r: &Vec<Option<f64>>| r.iter().flatten().copied().collect::<Vec<_>>();
        let shown_pins: Vec<&Vec<Option<f64>>> = pins.iter().filter_map(|i| readings.get(*i)).collect();
        let want = if shown_pins.is_empty() {
            text(readings.iter().flat_map(current))
        } else {
            shown_pins
                .iter()
                .map(|r| text(current(r).into_iter()))
                .collect::<Vec<_>>()
                .join("  ")
        };
        assert_eq!(tray_title(&pinned, &shown, UnixTime(1_000)), want);
    }

    // Requirement (docs/design.md Tray, Windows): the icon carries the percentage. Each digit lights
    // its cells; "–" lights a bar; the image stays 32 × 32 even for "100%".
    #[test]
    fn windows_icon_draws_the_percentage() {
        let lit = |t: &str| {
            percent_pixels(t)
                .chunks(4)
                .filter(|p| p == &[255, 255, 255, 255])
                .count()
        };
        assert_eq!(percent_pixels("100%").len(), 32 * 32 * 4);
        // 1 = 8 cells, 0 = 12 cells, – = 3 cells; each cell is 3 × 3 pixels.
        assert_eq!(lit("100%"), (8 + 12 + 12) * 9);
        assert_eq!(lit("–"), 3 * 9);
        assert_eq!(lit(""), 0);
    }
}
