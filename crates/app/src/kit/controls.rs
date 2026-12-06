//! Hairline controls (docs/design.md, Components): buttons, chip, segmented, switch, stepper, text
//! field shell, select trigger, menu, tooltip, badge, section header, tab item. Live controls take
//! `Look::Rest` and get hover and press from Rune's state fills; the gallery forces a `Look` to paint
//! every state side by side.

use rune::{Color, El, col, row, text};

use super::icons::{UiIcon, glyph};
use crate::hairline::{Ink, space, ty};

/// The state a control is painted in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Rest,
    Hover,
    Pressed,
    Focus,
    Disabled,
}

impl Look {
    pub const ALL: [Look; 5] = [Look::Rest, Look::Hover, Look::Pressed, Look::Focus, Look::Disabled];

    pub fn name(self) -> &'static str {
        match self {
            Look::Rest => "Default",
            Look::Hover => "Hover",
            Look::Pressed => "Pressed",
            Look::Focus => "Focus",
            Look::Disabled => "Disabled",
        }
    }
}

/// Opacity of a disabled control (docs/design.md, Buttons).
pub const DISABLED: f32 = 0.45;

/// Paints the state: fills for hover/press, the ring for focus, 45% for disabled.
fn state(e: El, look: Look, rest: Color, hover: Color, press: Color, ink: &Ink) -> El {
    match look {
        Look::Rest => e.fill(rest).hover_fill(hover).press_fill(press),
        Look::Hover => e.fill(hover),
        Look::Pressed => e.fill(press),
        Look::Focus => e.fill(rest).outline_static(ink),
        Look::Disabled => e.fill(rest).opacity(DISABLED).disabled(true),
    }
}

/// A static 2 px `fill` ring with a 2 px gap, for the gallery's Focus column.
trait Outline {
    fn outline_static(self, ink: &Ink) -> El;
}

impl Outline for El {
    fn outline_static(self, ink: &Ink) -> El {
        row()
            .padding(2.0)
            .radius(space::RADIUS_CONTROL + 2.0)
            .border(2.0, ink.fill)
            .child(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Default,
    Ghost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonSize {
    /// Height 28, padding 12.
    Regular,
    /// Height 24, padding 10.
    Small,
}

/// A text button: radius 6, label 12/500. Primary `pri`/`pri-ink`, default `btn` → `btn-h`,
/// ghost transparent → `btn`.
pub fn button(key: &str, label: &str, kind: ButtonKind, size: ButtonSize, look: Look, ink: &Ink) -> El {
    let (h, px) = match size {
        ButtonSize::Regular => (28.0, 12.0),
        ButtonSize::Small => (24.0, 10.0),
    };
    let (rest, hover, press, fg) = match kind {
        ButtonKind::Primary => (
            ink.pri,
            ink.pri.mix(ink.ink, 0.12),
            ink.pri.mix(ink.ink, 0.24),
            ink.pri_ink,
        ),
        ButtonKind::Default => (ink.btn, ink.btn_h, ink.btn_h.mix(ink.ink, 0.08), ink.ink),
        ButtonKind::Ghost => (Color::TRANSPARENT, ink.btn, ink.btn_h, ink.ink),
    };
    let e = row()
        .key(key.to_owned())
        .h(h)
        .px(px)
        .radius(space::RADIUS_CONTROL)
        .items_center()
        .justify_center()
        .role("button")
        .label(label.to_owned())
        .child(text(label.to_owned()).font(ty::BUTTON).color(fg).single_line());
    state(e, look, rest, hover, press, ink)
}

/// A text button with a leading 13 pt icon (Refresh in the Dashboard header).
pub fn icon_text_button(
    key: &str,
    i: UiIcon,
    label: &str,
    kind: ButtonKind,
    size: ButtonSize,
    look: Look,
    ink: &Ink,
) -> El {
    let (h, px) = match size {
        ButtonSize::Regular => (28.0, 12.0),
        ButtonSize::Small => (24.0, 10.0),
    };
    let (rest, hover, press, fg) = match kind {
        ButtonKind::Primary => (
            ink.pri,
            ink.pri.mix(ink.ink, 0.12),
            ink.pri.mix(ink.ink, 0.24),
            ink.pri_ink,
        ),
        ButtonKind::Default => (ink.btn, ink.btn_h, ink.btn_h.mix(ink.ink, 0.08), ink.ink),
        ButtonKind::Ghost => (Color::TRANSPARENT, ink.btn, ink.btn_h, ink.ink),
    };
    let e = row()
        .key(key.to_owned())
        .h(h)
        .px(px)
        .gap(6.0)
        .radius(space::RADIUS_CONTROL)
        .items_center()
        .justify_center()
        .role("button")
        .label(label.to_owned())
        .child(glyph(i, 13.0, fg))
        .child(text(label.to_owned()).font(ty::BUTTON).color(fg).single_line());
    state(e, look, rest, hover, press, ink)
}

/// A 26 pt square icon button: `muted` icon, `ink` and `btn` fill on hover; always labelled.
pub fn icon_button(key: &str, i: UiIcon, a11y: &str, look: Look, ink: &Ink) -> El {
    let fg = match look {
        Look::Hover | Look::Pressed => ink.ink,
        _ => ink.muted,
    };
    let e = row()
        .key(key.to_owned())
        .size(26.0, 26.0)
        .radius(space::RADIUS_CONTROL)
        .center()
        .role("button")
        .label(a11y.to_owned())
        .help(a11y.to_owned())
        .help_delay(TOOLTIP_DELAY_SECS)
        .hover_group_pointer()
        .child(glyph(i, 15.0, fg).group_color(ink.ink));
    state(e, look, Color::TRANSPARENT, ink.btn, ink.btn_h, ink)
}

/// A 26 pt pill chip; pinned: `sel` fill and a 1 px `fill` edge.
pub fn chip(key: &str, lead: Option<El>, label: &str, on: bool, look: Look, ink: &Ink) -> El {
    let mut e = row()
        .key(key.to_owned())
        .h(26.0)
        .px(10.0)
        .gap(space::TIGHT + 2.0)
        .radius(13.0)
        .items_center()
        .role("checkbox")
        .checked(on)
        .label(label.to_owned());
    if let Some(l) = lead {
        e = e.child(l);
    }
    e = e.child(text(label.to_owned()).font(ty::BUTTON).color(ink.ink).single_line());
    if on {
        e = e.border(1.0, ink.fill);
        state(
            e,
            look,
            ink.sel,
            ink.sel.mix(ink.fill, 0.08),
            ink.sel.mix(ink.fill, 0.16),
            ink,
        )
    } else {
        e = e.border(1.0, ink.hair);
        state(e, look, Color::TRANSPARENT, ink.btn, ink.btn_h, ink)
    }
}

/// A segmented control: 24 tall in a 2 pt `btn` track, active segment `raised` with a soft shadow.
/// `segment` attaches each option's handler (index, element) → element.
pub fn segmented(
    key: &str,
    labels: &[&str],
    current: usize,
    look: Look,
    ink: &Ink,
    segment: impl Fn(usize, El) -> El,
) -> El {
    let mut track = row()
        .key(key.to_owned())
        .h(24.0)
        .padding(2.0)
        .radius(space::RADIUS_CONTROL)
        .fill(ink.btn)
        .gap(2.0)
        .role("radiogroup");
    for (i, label) in labels.iter().enumerate() {
        let on = i == current;
        let mut s = row()
            .key(format!("{key}-{i}"))
            .h(20.0)
            .px(10.0)
            .radius(4.0)
            .center()
            .role("radio")
            .checked(on)
            .label((*label).to_owned())
            .child(
                text((*label).to_owned())
                    .font(ty::BUTTON)
                    .color(if on { ink.ink } else { ink.muted })
                    .single_line(),
            );
        s = if on {
            s.fill(ink.raised).shadow(1.0, 2.0, Color::BLACK.alpha(0.12))
        } else if look == Look::Hover && i == (current + 1) % labels.len() {
            s.fill(ink.btn_h)
        } else {
            s.hover_fill(ink.btn_h)
        };
        track = track.child(segment(i, s));
    }
    match look {
        Look::Disabled => track.opacity(DISABLED).disabled(true),
        Look::Focus => track.outline_static(ink),
        _ => track,
    }
}

/// A switch 34 × 20: `fill` track when on, `track` + hairline when off, white knob.
pub fn switch(key: &str, label: &str, on: bool, look: Look, ink: &Ink) -> El {
    let track_c = if on { ink.fill } else { ink.track.mix(ink.ink, 0.10) };
    let knob = row()
        .size(16.0, 16.0)
        .radius(8.0)
        .fill(Color::WHITE)
        .shadow(1.0, 2.0, Color::BLACK.alpha(0.25));
    let mut t = row()
        .key(key.to_owned())
        .size(34.0, 20.0)
        .radius(10.0)
        .padding(2.0)
        .fill(track_c)
        .items_center()
        .role("switch")
        .checked(on)
        .label(label.to_owned());
    t = if on { t.justify_end() } else { t.justify_start() };
    t = t.child(knob);
    match look {
        Look::Rest => t.hover_brightness(0.95),
        Look::Hover => t.fill(track_c.mix(ink.ink, 0.08)),
        Look::Pressed => t.fill(track_c.mix(ink.ink, 0.16)),
        Look::Focus => t.outline_static(ink),
        Look::Disabled => t.opacity(DISABLED).disabled(true),
    }
}

/// A stepper 28 tall: − value + in a `raised` field with a hairline edge. Returns
/// (whole, minus key, plus key) so a caller attaches handlers by key through `step`.
pub fn stepper(key: &str, value: &str, look: Look, ink: &Ink, step: impl Fn(i8, El) -> El) -> El {
    let side = |k: &str, i: UiIcon, a11y: &str, dir: i8| {
        let b = row()
            .key(format!("{key}-{k}"))
            .size(26.0, 26.0)
            .center()
            .radius(space::RADIUS_CONTROL - 1.0)
            .role("button")
            .label(a11y.to_owned())
            .child(glyph(i, 12.0, ink.muted));
        let b = match look {
            Look::Hover if dir > 0 => b.fill(ink.btn),
            Look::Pressed if dir > 0 => b.fill(ink.btn_h),
            _ => b.hover_fill(ink.btn).press_fill(ink.btn_h),
        };
        step(dir, b)
    };
    let e = row()
        .key(key.to_owned())
        .h(28.0)
        .radius(space::RADIUS_CONTROL)
        .fill(ink.raised)
        .border(1.0, ink.hair)
        .items_center()
        .child(side("minus", UiIcon::Minus, "Decrease", -1))
        .child(
            text(value.to_owned())
                .font(ty::FIGURE)
                .color(ink.ink)
                .w(44.0)
                .align(rune::Align::Center)
                .single_line(),
        )
        .child(side("plus", UiIcon::Plus, "Increase", 1));
    match look {
        Look::Focus => e.outline_static(ink),
        Look::Disabled => e.opacity(DISABLED).disabled(true),
        _ => e,
    }
}

/// The field shell: 28 tall, `raised`, 1 px `hair` edge (focus: `fill` edge + ring). `inner` is
/// the text input or a placeholder text.
pub fn field_shell(key: &str, inner: El, w: f32, look: Look, ink: &Ink) -> El {
    let e = row()
        .key(key.to_owned())
        .w(w)
        .h(28.0)
        .px(8.0)
        .radius(space::RADIUS_CONTROL)
        .fill(ink.raised)
        .items_center()
        .child(inner);
    match look {
        Look::Rest => e.border(1.0, ink.hair).hover_border(ink.hair.mix(ink.ink, 0.25)),
        Look::Hover | Look::Pressed => e.border(1.0, ink.hair.mix(ink.ink, 0.25)),
        Look::Focus => e.border(1.0, ink.fill).outline_static(ink),
        Look::Disabled => e.border(1.0, ink.hair).opacity(DISABLED).disabled(true),
    }
}

/// A text input styled as a Hairline field.
pub fn text_field(edit: &rune::TextEdit, key: &str, w: f32, ink: &Ink) -> El {
    rune::text_input(edit, ty::BODY)
        .key(key.to_owned())
        .single_line()
        .w(w)
        .h(28.0)
        .px(8.0)
        .radius(space::RADIUS_CONTROL)
        .fill(ink.raised)
        .border(1.0, ink.hair)
        .hover_border(ink.hair.mix(ink.ink, 0.25))
        .focus_border(ink.fill)
        .color(ink.ink)
}

/// A select trigger: the current choice and a chevron, as a default button.
pub fn select(key: &str, value: &str, look: Look, ink: &Ink) -> El {
    let e = row()
        .key(key.to_owned())
        .h(28.0)
        .pl(10.0)
        .pr(6.0)
        .gap(6.0)
        .radius(space::RADIUS_CONTROL)
        .items_center()
        .role("combobox")
        .label(value.to_owned())
        .child(text(value.to_owned()).font(ty::BODY).color(ink.ink).single_line())
        .child(glyph(UiIcon::ChevronDown, 12.0, ink.muted));
    // A field look (mockups: `raised` with a hairline edge), hover darkens the edge.
    let edge = ink.hair.mix(ink.ink, 0.25);
    match look {
        Look::Rest => e
            .fill(ink.raised)
            .border(1.0, ink.hair)
            .hover_border(edge)
            .press_fill(ink.sunken),
        Look::Hover => e.fill(ink.raised).border(1.0, edge),
        Look::Pressed => e.fill(ink.sunken).border(1.0, edge),
        Look::Focus => e.fill(ink.raised).border(1.0, ink.fill).outline_static(ink),
        Look::Disabled => e
            .fill(ink.raised)
            .border(1.0, ink.hair)
            .opacity(DISABLED)
            .disabled(true),
    }
}

/// One menu entry.
pub struct MenuItem<'a> {
    pub label: &'a str,
    pub checked: bool,
    pub destructive: bool,
    pub highlighted: bool,
}

/// A menu panel (select list, More menu, context menu): `raised`, radius 8, hairline edge, shadow.
pub fn menu(key: &str, items: &[MenuItem<'_>], ink: &Ink, item: impl Fn(usize, El) -> El) -> El {
    let mut m = col()
        .key(key.to_owned())
        .min_w(160.0)
        .padding(4.0)
        .radius(8.0)
        .fill(ink.raised)
        .border(1.0, ink.hair)
        .shadow(8.0, 24.0, Color::BLACK.alpha(0.18))
        .role("menu");
    for (i, it) in items.iter().enumerate() {
        let fg = if it.destructive { ink.crit_t } else { ink.ink };
        let mut r = row()
            .key(format!("{key}-{i}"))
            .h(26.0)
            .px(8.0)
            .gap(6.0)
            .radius(5.0)
            .items_center()
            .role("menuitem")
            .label(it.label.to_owned())
            .child(row().size(12.0, 12.0).center().child(if it.checked {
                glyph(UiIcon::Check, 12.0, ink.ink)
            } else {
                row()
            }))
            .child(text(it.label.to_owned()).font(ty::BODY).color(fg).single_line());
        r = if it.highlighted {
            r.fill(ink.sel)
        } else {
            r.hover_fill(ink.sel)
        };
        m = m.child(item(i, r));
    }
    m
}

/// The tooltip bubble (OpenUsage style: dark, 11/14, radius 6), shown after a 400 ms hover.
pub const TOOLTIP_DELAY_MS: u64 = 400;
/// The same delay in seconds, for Rune's `El::help_delay` / `HelpLook::delay`.
pub const TOOLTIP_DELAY_SECS: f64 = TOOLTIP_DELAY_MS as f64 / 1000.0;

/// Rune's tooltip (`El::help`) drawn as the kit bubble: `ink` fill, `bg` text, 11/14, radius 6,
/// opening after 400 ms. Installed per window by `hairline::focus_ring`.
pub fn tooltip_look(ink: &Ink) -> rune::HelpLook {
    rune::HelpLook::system(false)
        .fill(ink.ink)
        .ink(ink.bg)
        .radius(space::RADIUS_CONTROL)
        .padding(8.0, 4.0)
        .font(ty::MICRO)
        .delay(TOOLTIP_DELAY_SECS)
}

pub fn tooltip(text_s: &str, ink: &Ink) -> El {
    let (bg, fg) = (ink.ink, ink.bg);
    row()
        .px(8.0)
        .py(4.0)
        .radius(space::RADIUS_CONTROL)
        .fill(bg)
        .shadow(4.0, 12.0, Color::BLACK.alpha(0.2))
        .role("tooltip")
        .child(text(text_s.to_owned()).font(ty::MICRO).color(fg).single_line())
}

/// The badge: 11 pt in `btn`, radius 4 (Signed in, Detected, Proxy Hub).
pub fn badge(label: &str, ink: &Ink) -> El {
    row()
        .h(18.0)
        .px(6.0)
        .radius(4.0)
        .fill(ink.btn)
        .items_center()
        .child(text(label.to_owned()).font(ty::MICRO).color(ink.muted).single_line())
}

/// A section header: 11/14 `muted` 500 caps-free label with space above.
pub fn section_header(label: &str, ink: &Ink) -> El {
    row().pt(12.0).pb(6.0).child(
        text(label.to_owned())
            .font(rune::tok::TextStyle::new(11.0, 600.0).lh(14.0))
            .color(ink.muted)
            .single_line(),
    )
}

/// A toolbar tab: 84 × 48, icon over label, `btn` fill when active.
pub fn tab_item(key: &str, i: UiIcon, label: &str, on: bool, look: Look, ink: &Ink) -> El {
    let fg = if on || matches!(look, Look::Hover | Look::Pressed) {
        ink.ink
    } else {
        ink.muted
    };
    let e = col()
        .key(key.to_owned())
        .size(84.0, 48.0)
        .center()
        .gap(3.0)
        .radius(space::RADIUS_CONTROL)
        .role("tab")
        .checked(on)
        .label(label.to_owned())
        .hover_group_pointer()
        .child(glyph(i, 18.0, fg).group_color(ink.ink))
        .child(
            text(label.to_owned())
                .font(ty::MICRO)
                .color(fg)
                .group_color(ink.ink)
                .single_line(),
        );
    if on {
        state(e, look, ink.btn, ink.btn_h, ink.btn_h, ink)
    } else {
        state(e, look, Color::TRANSPARENT, ink.btn, ink.btn_h, ink)
    }
}
