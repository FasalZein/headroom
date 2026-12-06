//! Share screenshot (OpenUsage parity): one Account card rendered offscreen through Rune's public
//! render API (`rune::render::{Gpu, Offscreen, Renderer}` + `Runtime`, the path `--snap` uses) and
//! put on the clipboard as an image through Rune's clipboard worker (`Tx::copy_rich_then`: it owns
//! and serves the X11 selection and speaks Wayland natively). E-mails are always left out (`privacy::strip_emails`),
//! names masked while Privacy Mode is on (the model already did that).

use crate::view::{self, AccountView};
use headroom::hairline::{self, Ink, space};
use headroom_core::ProviderId;
use rune::{Cx, El, col, row};

/// What a shared picture shows.
pub(crate) enum Body {
    /// One Account card (account menu > Share screenshot).
    Account { provider: ProviderId, account: AccountView },
    /// The Priority tab (its footer copy button).
    Priority(view::Priority),
}

pub(crate) struct Card {
    pub body: Body,
    pub dark: bool,
}

/// The Priority tab with every e-mail removed from its texts.
pub(crate) fn card_priority(p: &view::Priority) -> view::Priority {
    let strip = headroom::privacy::strip_emails;
    let mut p = p.clone();
    for r in p
        .sections
        .iter_mut()
        .flat_map(|s| s.rows.iter_mut())
        .chain(p.used_up.iter_mut())
    {
        r.who = strip(&r.who);
        r.limit = card_limit(&r.limit);
    }
    for (_, who, why) in &mut p.notices {
        *who = strip(who);
        *why = strip(why);
    }
    p
}

/// A limit row as a shared card paints it: every text without e-mails (provider-supplied limit
/// labels can hold one, e.g. a Claude scope display name).
fn card_limit(l: &hairline::Limit) -> hairline::Limit {
    let strip = headroom::privacy::strip_emails;
    let opt = |t: &Option<String>| t.as_deref().map(strip);
    hairline::Limit {
        label: strip(&l.label),
        amount: opt(&l.amount),
        amount_tip: opt(&l.amount_tip),
        reset: opt(&l.reset),
        reset_tip: opt(&l.reset_tip),
        pace: opt(&l.pace),
        ..l.clone()
    }
}

/// The card's account with every e-mail removed from its texts and no live panels: no notice,
/// spend or Reset Credit panel, and no per-owner credit panels of a merged card (they name each
/// owning Account).
pub(crate) fn card_account(a: &AccountView) -> AccountView {
    let strip = headroom::privacy::strip_emails;
    let mut a = a.clone();
    a.label = strip(&a.label);
    a.plan = a.plan.as_deref().map(strip);
    a.notice = None;
    a.spend = None;
    a.reset_credits = None;
    a.owners = Vec::new();
    a.limits = a.limits.iter().map(card_limit).collect();
    a.balances = a.balances.iter().map(|b| strip(b)).collect();
    a
}

pub(crate) const NOOP: view::Actions = view::Actions {
    refresh: || {},
    sign_in: |_| {},
    dashboard: || {},
    settings: || {},
    add_account: || {},
    credit: view::CreditActions {
        use_credit: |_| {},
        cancel: |_| {},
        confirm: |_| {},
        retry: |_| {},
        select: |_, _| {},
        collapse: |_| {},
    },
    escape: |_| false,
    flip: |_| {},
    account: |_, _| {},
    provider: |_, _| {},
    tab: |_| {},
    copy_priority: || {},
    fix: |_| {},
    limit: |_, _, _| {},
    update: crate::updates::ACTIONS,
};

fn card_view(c: &Card, _: &mut Cx<Card>) -> El {
    let ink = Ink::of(c.dark);
    let card = col().key("share-card").w(360.0).fill(ink.bg).py(12.0).gap(space::ITEM);
    match &c.body {
        Body::Account { provider, account } => card
            .px(space::INSET)
            .child(
                row()
                    .gap(6.0)
                    .items_center()
                    .child(headroom::kit::provider_badge(*provider, 14.0, ink.ink))
                    .child(hairline::label(provider.name(), hairline::ty::PROVIDER, ink.ink)),
            )
            .child(view::account_el::<Card>(account, &ink, &NOOP)),
        Body::Priority(p) => card.child(view::priority_el::<Card>(p, &ink, &NOOP, false)),
    }
}

/// Renders the card at 2x: (width, height, tightly packed RGBA8).
pub(crate) fn render(card: Card) -> Result<(u32, u32, Vec<u8>), String> {
    use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
    let scale = 2.0;
    let dark = card.dark;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let gpu = Gpu::headless();
        let mut rt = rune::Runtime::new(card, card_view, (360.0, 800.0), rune::Env::new(dark, scale));
        for f in hairline::FONTS {
            rt.add_font(f);
        }
        rt.frame(0.0);
        let h = rt.content_height().max(1.0);
        rt.set_viewport((360.0, h), scale);
        rt.frame(0.0);
        let (w, h) = ((360.0 * scale) as u32, (h * scale).ceil() as u32);
        let target = Offscreen::new(&gpu.device, w, h);
        let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
        renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
        let mut rgba = target.read(&gpu.device);
        let h = trimmed_height(w, h, &rgba);
        rgba.truncate((w * h * 4) as usize);
        (w, h, rgba)
    }))
    .map_err(|_| "render share card: no GPU for an offscreen render".to_owned())
}

/// Headless layout fills the viewport: the height up to the last row that differs from the
/// background (the bottom-left pixel), plus a 12 pt margin.
fn trimmed_height(w: u32, h: u32, rgba: &[u8]) -> u32 {
    let stride = (w * 4) as usize;
    let bg = &rgba[rgba.len() - stride..][..4];
    let last = (0..h as usize)
        .rev()
        .find(|y| rgba[y * stride..(y + 1) * stride].chunks(4).any(|px| px != bg))
        .unwrap_or(0) as u32;
    (last + 24).min(h)
}

/// Share requests: each click takes the next generation; only the newest request's render may
/// write the clipboard, so a slow older render never replaces a newer copy. `line` is the outcome
/// shown at the top of the popup (sign-in progress, a separate line, wins over it).
#[derive(Debug, Default)]
pub(crate) struct Shares {
    generation: u64,
    /// What held when the newest request began: the OS clipboard's change counter
    /// (`rune::clipboard::revision`, None where the platform has none) and Privacy Mode.
    started: Moment,
    pub line: Option<String>,
}

/// The conditions a share card was made under; delivery compares them with the present.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Moment {
    pub clipboard: Option<u64>,
    pub privacy: bool,
}

impl Moment {
    /// Now: the clipboard's change counter and the Privacy Mode switch.
    pub fn now(privacy: bool) -> Self {
        Moment {
            clipboard: rune::clipboard::revision(),
            privacy,
        }
    }
}

impl Shares {
    /// A new share request (a click) made at `at`: its generation.
    pub fn begin(&mut self, at: Moment) -> u64 {
        self.generation += 1;
        self.started = at;
        self.generation
    }

    fn current(&self, generation: u64) -> bool {
        self.generation == generation
    }
}

/// A finished render of request `generation`, on the UI thread: copies the image unless a newer
/// request superseded it. `shares` reaches the state's `Shares` for the copy's outcome.
pub(crate) fn deliver<S: 'static>(
    s: &mut S,
    tx: &mut rune::Tx,
    shares: fn(&mut S) -> &mut Shares,
    generation: u64,
    rendered: Result<(u32, u32, Vec<u8>), String>,
    now: Moment,
) {
    if !shares(s).current(generation) {
        eprintln!("headroom: share card {generation} superseded, not copied");
        return;
    }
    // Another app wrote the clipboard, or Privacy Mode changed, while the card was made: the
    // user's newer clipboard stays, and a card made under the other privacy setting is dropped
    // (review C share.rs:188). Where the platform has no change counter (Linux) only the privacy
    // check applies.
    let started = shares(s).started;
    if started.privacy != now.privacy {
        shares(s).line = Some("Not copied: Privacy Mode changed while the card was made.".into());
        return;
    }
    if let (Some(a), Some(b)) = (started.clipboard, now.clipboard)
        && a != b
    {
        shares(s).line = Some("Not copied: the clipboard changed while the card was made.".into());
        return;
    }
    let (w, h, rgba) = match rendered {
        Ok(r) => r,
        Err(e) => {
            eprintln!("headroom: {e}");
            shares(s).line = Some(e);
            return;
        }
    };
    let Some(image) = rune::ClipboardImage::from_rgba(w, h, &rgba) else {
        shares(s).line = Some(format!("copy share card ({w}x{h}): not an image the clipboard takes"));
        return;
    };
    tx.copy_rich_then(
        rune::ClipboardContent::default().with_image(image),
        move |s: &mut S, result, _| {
            let shares = shares(s);
            if !shares.current(generation) {
                return;
            }
            shares.line = Some(match result {
                Ok(()) => {
                    eprintln!("headroom: share card copied {w}x{h}");
                    "Card copied to the clipboard.".to_owned()
                }
                Err(e) => format!("copy share card ({w}x{h}) to the clipboard: {e}"),
            });
        },
    );
}

/// Share screenshot copies the requested card (docs/spec.md, Share): an older render finishing
/// after a newer one leaves the newer card on the clipboard (review chunk C, windows.rs:447).
#[cfg(test)]
mod deliver_tests {
    use super::*;

    #[derive(Default)]
    struct S {
        shares: Shares,
    }

    fn shares(s: &mut S) -> &mut Shares {
        &mut s.shares
    }

    fn image(shade: u8) -> Result<(u32, u32, Vec<u8>), String> {
        Ok((2, 1, vec![shade, shade, shade, 255, shade, shade, shade, 255]))
    }

    fn runtime() -> (rune::Runtime<S>, rune::clipboard::MemoryClipboard) {
        let mut rt = rune::Runtime::new(
            S::default(),
            |_, _| rune::el(),
            (10.0, 10.0),
            rune::Env::new(false, 1.0),
        );
        let clip = rune::clipboard::memory();
        rt.use_clipboard(&clip);
        (rt, clip)
    }

    fn png(clip: &rune::clipboard::MemoryClipboard) -> Option<Vec<u8>> {
        clip.content().and_then(|c| c.image().map(|i| i.png().to_vec()))
    }

    const AT: Moment = Moment {
        clipboard: Some(7),
        privacy: false,
    };

    // Requirement (review C share.rs:188): a render that finishes after another app wrote the
    // clipboard, or after Privacy Mode changed, leaves the clipboard as it is and says why.
    #[test]
    fn a_share_finishing_after_an_outside_change_is_not_copied() {
        for later in [
            Moment {
                clipboard: Some(8),
                ..AT
            },
            Moment { privacy: true, ..AT },
        ] {
            let (mut rt, clip) = runtime();
            let a = rt.state.shares.begin(AT);
            rt.update(move |s: &mut S, tx| deliver(s, tx, shares, a, image(10), later));
            rt.frame(0.0);
            rt.frame(0.0);
            assert_eq!(png(&clip), None, "copied despite {later:?}");
            assert!(
                rt.state
                    .shares
                    .line
                    .as_deref()
                    .is_some_and(|l| l.starts_with("Not copied"))
            );
        }
    }

    #[test]
    fn a_slow_older_share_does_not_replace_a_newer_copy() {
        let (mut rt, clip) = runtime();
        let a = rt.state.shares.begin(AT);
        let b = rt.state.shares.begin(AT);
        rt.update(move |s: &mut S, tx| deliver(s, tx, shares, b, image(200), AT));
        rt.frame(0.0);
        rt.frame(0.0);
        let after_b = png(&clip).expect("B on the clipboard");
        assert_eq!(rt.state.shares.line.as_deref(), Some("Card copied to the clipboard."));
        rt.update(move |s: &mut S, tx| deliver(s, tx, shares, a, image(10), AT));
        rt.frame(0.0);
        rt.frame(0.0);
        assert_eq!(png(&clip), Some(after_b), "A's late render replaced B");
    }

    #[test]
    fn the_newest_share_reaches_the_clipboard() {
        let (mut rt, clip) = runtime();
        let a = rt.state.shares.begin(AT);
        rt.update(move |s: &mut S, tx| deliver(s, tx, shares, a, image(10), AT));
        rt.frame(0.0);
        rt.frame(0.0);
        assert_eq!(clip.content().and_then(|c| c.image().map(|i| i.size())), Some((2, 1)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::TestCase;
    use hegel::generators as gs;

    // Requirement (owner 2026-12-06: the shared Priority PNG has no Fix button): a shared Priority
    // picture with Needs attention notices draws them but no "Fix in All usage" button.
    #[test]
    fn a_shared_priority_picture_has_no_fix_button() {
        let p = view::Priority {
            sections: Vec::new(),
            all_clear: false,
            notices: vec![("codex:a".into(), "Codex".into(), "login expired".into())],
            used_up: Vec::new(),
            empty: Some("No account could be read."),
        };
        let card = Card {
            body: Body::Priority(p),
            dark: false,
        };
        let mut rt = rune::Runtime::new(card, card_view, (360.0, 800.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        assert!(rt.presented("pri-note-0").is_some(), "the notice is drawn");
        assert!(
            rt.presented("pri-note-fix").is_none(),
            "no Fix button in a shared picture"
        );
    }

    fn limit(label: String) -> headroom::hairline::Limit {
        headroom::hairline::Limit {
            window_id: "w".into(),
            pinned: false,
            label,
            percent: Some(90.0),
            elapsed: None,
            reset: Some("in 2h".into()),
            pace: None,
            stale: false,
            amount: Some("10% left".into()),
            amount_tip: None,
            reset_tip: None,
            thresholds: headroom_core::AlertThresholds::DEFAULT,
            targets: None,
        }
    }

    // Requirement (Share screenshot: e-mails left out, docs/spec.md:337; review P1 share.rs:44/46): no
    // text of a shared card holds an e-mail, including a merged card's credit owners and
    // provider-supplied limit labels, while the non-identifying name text survives.
    #[hegel::test(test_cases = 200)]
    fn a_shared_card_holds_no_email(tc: TestCase) {
        let name = tc.draw(
            gs::text()
                .alphabet("abcdefghijklmnopqrstuvwxyz")
                .min_size(1)
                .max_size(12),
        );
        let owner = |id: &str, mail: &str| AccountView {
            id: id.into(),
            label: format!("{name} {mail}"),
            plan: None,
            notice: None,
            limits: vec![limit(format!("Scope {mail}"))],
            balances: Vec::new(),
            reset_credits: Some(1),
            can_spend: true,
            spend: None,
            pinned: false,
            menu: headroom::interact::AccountMenu {
                pinned: false,
                relogin: headroom::interact::Relogin::None,
                removable: false,
                can_share: true,
                merged: false,
            },
            owners: Vec::new(),
        };
        let a = AccountView {
            id: "claude:x".into(),
            label: format!("{name} me@example.com"),
            plan: Some(format!("Max for team@corp.io {name}")),
            notice: None,
            limits: vec![limit(format!("Weekly for scope@corp.io {name}"))],
            balances: vec!["owner a@b.co: $1 left".to_owned()],
            reset_credits: Some(2),
            can_spend: true,
            spend: None,
            pinned: false,
            menu: headroom::interact::AccountMenu {
                pinned: false,
                relogin: headroom::interact::Relogin::None,
                removable: false,
                can_share: true,
                merged: true,
            },
            owners: vec![
                owner("claude:a", "one@example.com"),
                owner("claude:b", "two@example.org"),
            ],
        };
        let c = card_account(&a);
        let text = format!("{c:?}");
        assert!(!text.contains('@'), "{text}");
        assert!(c.label.contains(&name), "{}", c.label);
        assert!(c.limits[0].label.contains(&name), "{}", c.limits[0].label);
        // The Priority picture: rows and notices hold no e-mail either.
        let row = view::PriorityRow {
            key: "pri-1".into(),
            account_id: "claude:x".into(),
            who: format!("Claude {name} me@example.com"),
            limit: limit(format!("Scope of lead@corp.io {name}")),
        };
        let p = view::Priority {
            sections: vec![view::PrioritySection {
                title: "Running out",
                rows: vec![row.clone()],
            }],
            all_clear: false,
            notices: vec![(
                "codex:a".into(),
                format!("Codex x@y.io {name}"),
                "login a@b.c expired".into(),
            )],
            used_up: vec![row],
            empty: None,
        };
        let text = format!("{:?}", card_priority(&p));
        assert!(!text.contains('@'), "{text}");
    }
}
