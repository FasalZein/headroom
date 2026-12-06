//! Hairline design tokens and the shared limit row (docs/design.md). The tray popup uses them now;
//! the Dashboard table and drawer reuse the same row, bar and colour roles.

use rune::color::hex;
use rune::tok::TextStyle;
use rune::{Align, Color, El, Tx, col, row, text};

use crate::limits::Level;
use headroom_core::AlertThresholds;

/// Colour roles (docs/design.md, Tokens). Components use roles, never raw values.
#[derive(Clone, Copy, Debug)]
pub struct Ink {
    pub ink: Color,
    pub muted: Color,
    pub faint: Color,
    pub bg: Color,
    pub sunken: Color,
    pub raised: Color,
    pub pop: Color,
    pub hair: Color,
    pub track: Color,
    pub fill: Color,
    pub fill_t: Color,
    pub warn: Color,
    pub warn_t: Color,
    pub crit: Color,
    pub crit_t: Color,
    pub btn: Color,
    pub btn_h: Color,
    pub sel: Color,
    pub pri: Color,
    pub pri_ink: Color,
}

fn c(s: &str) -> Color {
    match hex(s) {
        Some(c) => c,
        None => unreachable!("token {s} is a valid hex colour"),
    }
}

impl Ink {
    pub fn of(dark: bool) -> Self {
        if dark { Self::dark() } else { Self::light() }
    }

    pub fn light() -> Self {
        Ink {
            ink: c("#191d23"),
            muted: c("#5f646a"),
            faint: c("#82878c"),
            bg: c("#fbfaf8"),
            sunken: c("#f4f2ef"),
            raised: c("#ffffff"),
            pop: c("#f8f6f4db"),
            hair: c("#191d231a"),
            track: c("#191d2317"),
            fill: c("#1b77c8"),
            fill_t: c("#0064b4"),
            warn: c("#d27908"),
            warn_t: c("#9d5300"),
            crit: c("#d72828"),
            crit_t: c("#c2181d"),
            btn: c("#191d2312"),
            btn_h: c("#191d231c"),
            sel: c("#1b77c81a"),
            pri: c("#1b77c8"),
            pri_ink: c("#ffffff"),
        }
    }

    pub fn dark() -> Self {
        Ink {
            ink: c("#eef0f3"),
            muted: c("#a0a5ab"),
            faint: c("#7c8186"),
            bg: c("#181a1c"),
            sunken: c("#111315"),
            raised: c("#212326"),
            pop: c("#1c1e22d6"),
            hair: c("#ffffff17"),
            track: c("#ffffff1a"),
            fill: c("#5ca3ec"),
            fill_t: c("#7bb6f5"),
            warn: c("#f0a646"),
            warn_t: c("#f1af57"),
            crit: c("#f75d59"),
            crit_t: c("#ff7a73"),
            btn: c("#ffffff17"),
            btn_h: c("#ffffff21"),
            sel: c("#5ca3ec29"),
            pri: c("#5ca3ec"),
            pri_ink: c("#0b1723"),
        }
    }

    /// Bar colour for a state.
    pub fn bar(&self, level: Level) -> Color {
        match level {
            Level::Normal => self.fill,
            Level::Warn => self.warn,
            Level::Critical => self.crit,
        }
    }

    /// Text colour for a percent in a state.
    pub fn figure(&self, level: Level) -> Color {
        match level {
            Level::Normal => self.ink,
            Level::Warn => self.warn_t,
            Level::Critical => self.crit_t,
        }
    }
}

/// Type roles (docs/design.md, Type). Figures use the mono face.
pub mod ty {
    use rune::tok::TextStyle;
    pub const SUMMARY: TextStyle = TextStyle::new(14.0, 600.0).lh(18.0);
    /// Dashboard and Settings window summary.
    pub const WINDOW_SUMMARY: TextStyle = TextStyle::new(15.0, 600.0).lh(20.0);
    pub const BODY: TextStyle = TextStyle::new(13.0, 400.0).lh(18.0);
    pub const NAME: TextStyle = TextStyle::new(13.0, 500.0).lh(18.0);
    pub const PROVIDER: TextStyle = TextStyle::new(13.0, 600.0).lh(18.0);
    pub const SMALL: TextStyle = TextStyle::new(12.0, 400.0).lh(16.0);
    pub const BUTTON: TextStyle = TextStyle::new(12.0, 500.0).lh(16.0);
    pub const MICRO: TextStyle = TextStyle::new(11.0, 400.0).lh(14.0);
    use rune::Family;
    /// JetBrains Mono, registered at launch from `FONTS`; Rune falls back to the sans face if it
    /// is missing.
    pub const FIGURES_FACE: Family = Family::Named("JetBrains Mono");
    pub const FIGURE: TextStyle = TextStyle::new(12.0, 400.0)
        .lh(16.0)
        .family(FIGURES_FACE)
        .tracking(-0.12)
        .features("'tnum' 1");
    pub const FIGURE_CRIT: TextStyle = TextStyle::new(12.0, 500.0)
        .lh(16.0)
        .family(FIGURES_FACE)
        .tracking(-0.12)
        .features("'tnum' 1");
}

/// Spacing and size steps (docs/design.md, Spacing, Radii).
pub mod space {
    pub const TIGHT: f32 = 4.0;
    pub const ITEM: f32 = 8.0;
    pub const ROW_GAP: f32 = 10.0;
    pub const INSET: f32 = 16.0;
    pub const LIMIT_ROW_H: f32 = 22.0;
    pub const RADIUS_BAR: f32 = 2.0;
    pub const RADIUS_CONTROL: f32 = 6.0;
    pub const RADIUS_POPUP: f32 = 12.0;
    /// Limit row grid: label 88 · bar 1fr · % 34 · reset 70.
    pub const COL_LABEL: f32 = 88.0;
    pub const COL_PERCENT: f32 = 34.0;
    /// Wide enough for the longest reset text at FIGURE (12 pt mono, 7.2 pt a character): "Thu 11:54am".
    pub const COL_RESET: f32 = 82.0;
}

/// JetBrains Mono Regular and Medium (SIL OFL 1.1, crates/app/fonts/OFL.txt), v2.304.
pub const FONTS: [&[u8]; 2] = [
    include_bytes!("../fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../fonts/JetBrainsMono-Medium.ttf"),
];

/// Opacity of a stale row (login expired, offline, read failed).
pub const STALE: f32 = 0.45;

/// One Usage Window as the shared row shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Limit {
    /// The Usage Window id (limit menu: pin to Priority, hide).
    pub window_id: String,
    /// Pinned to the Priority tab (limit menu).
    pub pinned: bool,
    pub label: String,
    /// Percent used; None when the Window Reset passed and no newer reading exists.
    pub percent: Option<f64>,
    /// Elapsed share of the window, 0..=1, for the pace tick; None hides the tick.
    pub elapsed: Option<f64>,
    /// "22m", "Thu 09:00", "Jan 1"; None when unknown or passed.
    pub reset: Option<String>,
    /// Pace words for the accessible label ("29% ahead"); None without a pace.
    pub pace: Option<String>,
    /// Shown at 45% opacity (last values of a failed read).
    pub stale: bool,
    /// The amount under the display preferences ("58%" left, `display::row_text`); None shows
    /// `percent` as used.
    pub amount: Option<String>,
    /// The other amount ("42% used"), the amount's tooltip.
    pub amount_tip: Option<String>,
    /// The reset in the other format, the reset's tooltip.
    pub reset_tip: Option<String>,
    /// The user's warn and critical thresholds (Settings → Alerts).
    pub thresholds: AlertThresholds,
    /// The stored Accounts a limit menu pick writes to, fixed when the row was built: a merged
    /// card's members reporting this window (review C windows.rs:503). None: the row's own Account.
    pub targets: Option<Vec<String>>,
}

impl Limit {
    /// The Accounts a limit menu pick on this row of Account `account` acts on.
    pub fn pick_targets(&self, account: &str) -> Vec<String> {
        self.targets.clone().unwrap_or_else(|| vec![account.to_owned()])
    }
}

impl Limit {
    pub fn level(&self) -> Level {
        self.percent.map_or(Level::Normal, |p| Level::of(p, self.thresholds))
    }

    /// The usage bar's tooltip: pace and where it lands at reset (`limits::pace_tip`); None
    /// without a pace.
    pub fn pace_tip(&self) -> Option<String> {
        self.percent
            .zip(self.elapsed)
            .map(|(p, e)| crate::limits::pace_tip(p, e))
    }

    /// "Weekly 41% used, 29% ahead, refills Thu 09:00".
    pub fn a11y_label(&self) -> String {
        let mut s = match self.percent {
            Some(p) => format!("{} {}% used", self.label, p.round()),
            None => format!("{} refilled, waiting for the next reading", self.label),
        };
        if let Some(p) = &self.pace {
            s.push_str(&format!(", {p}"));
        }
        if let Some(r) = &self.reset {
            s.push_str(&format!(", refills {r}"));
        }
        s
    }
}

/// The usage bar: 4 pt track, fill to the % used in the state colour, 2 × 12 pace tick.
pub fn usage_bar(key: &str, limit: &Limit, ink: &Ink) -> El {
    let fill = limit.percent.map_or(0.0, |p| (p / 100.0).clamp(0.0, 1.0)) as f32;
    let track = row()
        .key(format!("{key}-track"))
        .w_full()
        .h(4.0)
        .radius(space::RADIUS_BAR)
        .fill(ink.track)
        .child(
            row()
                .key(format!("{key}-fill"))
                .w_frac(fill)
                .h_full()
                .radius(space::RADIUS_BAR)
                .fill(ink.bar(limit.level()))
                // New values tween 240 ms ease-out; the first paint lands at once.
                .frame_motion(rune::Curve::tween(0.24, rune::Easing::EASE_OUT)),
        );
    let mut bar = col()
        .key(format!("{key}-bar"))
        .grow(1.0)
        .h(12.0)
        .justify_center()
        .child(track);
    if let Some(e) = limit.elapsed {
        bar = bar.child(
            row()
                .key(format!("{key}-pace"))
                .absolute(0.0, 0.0)
                .w_full()
                .h(12.0)
                .child(row().w_frac(e as f32).h(12.0))
                .child(
                    row()
                        .key(format!("{key}-tick"))
                        .w(2.0)
                        .h(12.0)
                        .ml(-1.0)
                        .fill(ink.ink.alpha(0.55)),
                ),
        );
    }
    bar.role("meter")
        .range_value(limit.percent.unwrap_or(0.0), 0.0, 100.0)
        .label(limit.a11y_label())
}

/// The shared limit row: label 88 · bar · % 34 · reset 70, gap 10, height 22.
pub fn limit_row(key: &str, limit: &Limit, ink: &Ink) -> El {
    limit_row_with::<()>(key, limit, ink, None)
}

/// `limit_row` with OpenUsage's interactions: a click on the amount or the reset runs `flip`
/// (`interact::Toggle::Amount` / `Reset`); the amount, the reset and the bar (pace) show the
/// other reading as a tooltip after 400 ms (the window's kit `HelpLook`).
pub fn limit_row_with<S: 'static>(
    key: &str,
    limit: &Limit,
    ink: &Ink,
    flip: Option<fn(crate::interact::Toggle)>,
) -> El {
    use crate::interact::Toggle;
    let tip = |e: El, t: &Option<String>| match t {
        Some(t) => e.help(t.clone()).help_delay(crate::kit::controls::TOOLTIP_DELAY_SECS),
        None => e,
    };
    let click = |e: El, t: Toggle| match flip {
        Some(f) => e.role("button").on_press_tx(move |_: &mut S, _: &mut rune::Tx| f(t)),
        None => e,
    };
    let level = limit.level();
    let percent = match limit.percent {
        Some(p) => {
            text(limit.amount.clone().unwrap_or_else(|| format!("{}%", p.round()))).font(if level == Level::Critical {
                ty::FIGURE_CRIT
            } else {
                ty::FIGURE
            })
        }
        None => text("–").font(ty::FIGURE),
    };
    let r = row()
        .key(key.to_owned())
        .w_full()
        .h(space::LIMIT_ROW_H)
        .items_center()
        .gap(space::ROW_GAP)
        .child(
            text(limit.label.clone())
                .key(format!("{key}-label"))
                .font(ty::BODY)
                .color(ink.muted)
                .w(space::COL_LABEL)
                .single_line()
                .truncate(),
        )
        .child(tip(usage_bar(key, limit, ink), &limit.pace_tip()))
        .child(click(
            tip(
                percent
                    .key(format!("{key}-pct"))
                    .color(ink.figure(level))
                    .w(space::COL_PERCENT)
                    .align(Align::End)
                    .single_line(),
                &limit.amount_tip,
            ),
            Toggle::Amount,
        ))
        .child(click(
            tip(
                text(limit.reset.clone().unwrap_or_default())
                    .key(format!("{key}-reset"))
                    .font(ty::FIGURE)
                    .color(ink.muted)
                    .w(space::COL_RESET)
                    .align(Align::End)
                    .single_line(),
                &limit.reset_tip,
            ),
            Toggle::Reset,
        ));
    if limit.stale { r.opacity(STALE) } else { r }
}

/// A 1 pt hairline separator.
pub fn hairline(key: &str, ink: &Ink) -> El {
    row().key(key.to_owned()).w_full().h(1.0).fill(ink.hair)
}

/// A small default button (height 24, padding 10, radius 6, label 500).
pub fn button_sm(key: &str, label: &str, ink: &Ink) -> El {
    row()
        .key(key.to_owned())
        .h(24.0)
        .px(10.0)
        .radius(space::RADIUS_CONTROL)
        .fill(ink.btn)
        .hover_fill(ink.btn_h)
        .items_center()
        .role("button")
        .label(label.to_owned())
        .child(text(label.to_owned()).font(ty::BUTTON).color(ink.ink).single_line())
}

/// The keyboard focus ring of every control in a window (docs/design.md, Buttons: "Focus: 2 px
/// `fill` ring with a 2 px offset on every control"). Call it on every run of the view.
/// Every pressable control (button, tab, checkbox, switch, radio, combobox role with `on_press`)
/// is a Tab stop in document order (`Cx::web_focus`); Space and Return press the focused one.
pub fn focus_ring<S>(cx: &mut rune::Cx<S>, ink: &Ink) {
    cx.focus_ring(2.0, 2.0, ink.fill);
    cx.web_focus();
    cx.press_on_return();
    cx.help_look(crate::kit::tooltip_look(ink));
}

/// The in-window menu for a pop-up or context menu on a platform without native ones (Linux:
/// Rune's `App::on_popup_menu` hands the request to the app, `rune::popup_menu_supported` is
/// false there). Drawn as the kit menu under its anchor; a pick or Escape / outside click answers
/// the original `Tx::popup_menu` callback through `Tx::resolve_popup_menu`. `close` clears
/// the request from the state.
pub fn fallback_menu<S: 'static>(req: &rune::PopupMenuRequest, window: (f32, f32), ink: &Ink, close: fn(&mut S)) -> El {
    let items: Vec<&rune::PopupItem> = req
        .menu()
        .entries()
        .iter()
        .filter_map(|e| match e {
            rune::PopupEntry::Item(i) => Some(i),
            _ => None,
        })
        .collect();
    let rows: Vec<(String, bool, bool)> = items
        .iter()
        .map(|i| (i.title().to_owned(), i.is_checked(), i.is_enabled()))
        .collect();
    let ids: Vec<String> = items.iter().map(|i| i.id().to_owned()).collect();
    let (below, above, x) = match req.anchor_rect() {
        Some([x, y, _, h]) => (y + h + 4.0, y - 4.0, x),
        None => (req.point().y, req.point().y, req.point().x),
    };
    let at = menu_origin(x, below, above, rows.len(), req.min_width(), window);
    in_window_menu(
        "fallback-menu",
        &rows,
        at,
        req.min_width(),
        ink,
        move |s: &mut S, tx: &mut Tx, i| {
            close(s);
            tx.resolve_popup_menu(Some(&ids[i]));
        },
        move |s: &mut S, tx: &mut Tx| {
            close(s);
            tx.resolve_popup_menu(None);
        },
    )
}

/// The outer size of a kit menu of `items` rows (kit::menu: 4 pt padding, 26 pt rows, 1 pt border).
fn menu_size(items: usize, min_w: f32) -> (f32, f32) {
    (min_w.max(160.0), 10.0 + 26.0 * items as f32)
}

/// Where an in-window menu of `items` rows opens: at `below` (under its anchor) when it fits the
/// window, else ending at `above`; never past the window's right or bottom edge, never above or
/// left of its origin (review C hairline.rs:414).
pub fn menu_origin(x: f32, below: f32, above: f32, items: usize, min_w: f32, window: (f32, f32)) -> (f32, f32) {
    let (w, h) = menu_size(items, min_w);
    let x = x.min(window.0 - w).max(0.0);
    let y = if below + h <= window.1 { below } else { above - h };
    (x, y.min(window.1 - h).max(0.0))
}

/// The kit menu drawn in the window (rows: title, checked, enabled) at `at`: pointer or Tab +
/// Return picks a row (`pick` gets its index), Escape or a click outside dismisses it.
pub fn in_window_menu<S: 'static>(
    key: &str,
    rows: &[(String, bool, bool)],
    at: (f32, f32),
    min_w: f32,
    ink: &Ink,
    pick: impl Fn(&mut S, &mut Tx, usize) + Clone + 'static,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let items: Vec<crate::kit::MenuItem<'_>> = rows
        .iter()
        .map(|(label, checked, _)| crate::kit::MenuItem {
            label,
            checked: *checked,
            destructive: false,
            highlighted: false,
        })
        .collect();
    let enabled: Vec<bool> = rows.iter().map(|r| r.2).collect();
    crate::kit::menu(key, &items, ink, move |i, e| {
        if !enabled[i] {
            return e.opacity(crate::kit::DISABLED).disabled(true);
        }
        let pick = pick.clone();
        e.focusable(true).on_press_tx(move |s: &mut S, tx: &mut Tx| {
            eprintln!("headroom: in-window menu pick {i}");
            pick(s, tx, i);
        })
    })
    .absolute(at.0, at.1)
    .min_w(menu_size(rows.len(), min_w).0)
    .modal_tx(true, move |s: &mut S, tx: &mut Tx| {
        eprintln!("headroom: in-window menu dismissed");
        dismiss(s, tx);
    })
}

/// A 26 pt square icon button with an accessible label (the kit's, at rest).
pub fn icon_button(key: &str, icon: crate::kit::UiIcon, a11y: &str, ink: &Ink) -> El {
    crate::kit::icon_button(key, icon, a11y, crate::kit::Look::Rest, ink)
}

/// A skeleton block in the row shapes (first fetch).
pub fn skeleton(key: &str, w: f32, h: f32, ink: &Ink) -> El {
    row()
        .key(key.to_owned())
        .w(w)
        .h(h)
        .radius(space::RADIUS_BAR)
        .fill(ink.track)
}

/// Text in a role style.
pub fn label(s: impl Into<String>, style: TextStyle, color: Color) -> El {
    text(s).font(style).color(color)
}

/// The in-window menu (Linux, where Rune has no native pop-up menus): a pick and a dismissal each
/// answer the original Tx::popup_menu callback once (review chunk C, settings.rs:477 / popup.rs:304).
#[cfg(test)]
mod fallback_menu_tests {
    use rune::{App, AppSpec, Cx, Env, Key, KeyEvent, PopupItem, PopupMenu, PopupMenuRequest, Tx};

    use super::*;

    #[derive(Default)]
    struct Demo {
        menu: Option<PopupMenuRequest>,
        picks: Vec<Option<String>>,
    }

    fn view(s: &Demo, cx: &mut Cx<Demo>) -> El {
        let ink = Ink::of(false);
        focus_ring(cx, &ink);
        let mut page = col().key("page").w(400.0).h(300.0).child(
            row()
                .key("open")
                .size(120.0, 28.0)
                .role("button")
                .label("Refresh every")
                .on_press_tx(|_: &mut Demo, tx: &mut Tx| {
                    let menu = PopupMenu::new()
                        .item(PopupItem::new("5", "5 minutes"))
                        .item(PopupItem::new("15", "15 minutes").checked(true));
                    tx.popup_menu(menu, "open", |s: &mut Demo, picked, _| {
                        s.picks.push(picked.map(str::to_owned))
                    });
                }),
        );
        if let Some(req) = &s.menu {
            page = page.child(fallback_menu(req, (400.0, 300.0), &ink, |s: &mut Demo| s.menu = None));
        }
        page
    }

    fn runtime() -> rune::Runtime<Demo> {
        App::new(AppSpec::new("fallback", (400.0, 300.0), Demo::default, view))
            .in_window_popup_menus(true)
            .on_popup_menu(|s: &mut Demo, req, _| s.menu = Some(req))
            .headless_runtime((400.0, 300.0), Env::new(false, 1.0))
    }

    fn click(rt: &mut rune::Runtime<Demo>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not mounted"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        rt.frame(0.0);
    }

    // Requirement (review C hairline.rs:414): an in-window menu opened anywhere in a window big
    // enough for it lies wholly inside the window; it opens under the anchor whenever it fits
    // there. Oracle: the menu's rectangle from kit::menu's geometry (4 pt padding, 26 pt rows,
    // 1 pt border, 160 pt minimum width), computed here independently.
    #[hegel::test(test_cases = 500)]
    fn in_window_menus_stay_inside_the_window(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(8));
        let (mw, mh) = (160.0_f32, 8.0 + 2.0 + 26.0 * n as f32);
        let ww = tc.draw(gs::integers::<u32>().min_value(160).max_value(1400)) as f32;
        let wh = tc.draw(gs::integers::<u32>().min_value(mh as u32 + 1).max_value(900)) as f32;
        let x = tc.draw(gs::integers::<u32>().max_value(ww as u32)) as f32;
        let above = tc.draw(gs::integers::<u32>().max_value(wh as u32)) as f32;
        let below = (above + tc.draw(gs::integers::<u32>().max_value(40)) as f32).min(wh);
        let (ox, oy) = menu_origin(x, below, above, n, 0.0, (ww, wh));
        assert!(ox >= 0.0 && ox + mw <= ww + 0.01, "x {ox} in {ww}");
        assert!(oy >= 0.0 && oy + mh <= wh + 0.01, "y {oy} h {mh} in {wh}");
        if below + mh <= wh {
            assert_eq!(oy, below);
        }
    }

    #[test]
    fn a_pick_in_the_in_window_menu_reaches_the_callback() {
        let mut rt = runtime();
        rt.frame(0.0);
        click(&mut rt, "open");
        assert!(rt.find("fallback-menu").is_some(), "menu drawn in the window");
        click(&mut rt, "fallback-menu-0");
        assert_eq!(rt.state.picks, [Some("5".to_owned())]);
        assert!(rt.find("fallback-menu").is_none(), "menu closes after a pick");
    }

    #[test]
    fn escape_dismisses_the_in_window_menu_with_no_pick() {
        let mut rt = runtime();
        rt.frame(0.0);
        click(&mut rt, "open");
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Default::default(),
        });
        rt.frame(0.0);
        rt.frame(0.0);
        assert_eq!(rt.state.picks, [None]);
        assert!(rt.find("fallback-menu").is_none());
    }
}
