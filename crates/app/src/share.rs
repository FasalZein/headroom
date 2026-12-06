//! Share screenshot (OpenUsage parity): one Account card rendered offscreen through Rune's public
//! render API (`rune::render::{Gpu, Offscreen, Renderer}` + `Runtime`, the path `--snap` uses) and
//! put on the clipboard as an image (arboard). E-mails are always left out (`privacy::strip_emails`),
//! names masked while Privacy Mode is on (the model already did that).

use crate::view::{self, AccountView};
use headroom::hairline::{self, Ink, space};
use headroom_core::ProviderId;
use rune::{Cx, El, col, row};

/// What one shared card shows.
pub(crate) struct Card {
    pub provider: ProviderId,
    pub account: AccountView,
    pub dark: bool,
}

/// The card's account with every e-mail removed from its texts and no live panels.
pub(crate) fn card_account(a: &AccountView) -> AccountView {
    let strip = headroom::privacy::strip_emails;
    let mut a = a.clone();
    a.label = strip(&a.label);
    a.plan = a.plan.as_deref().map(strip);
    a.notice = None;
    a.spend = None;
    a.reset_credits = None;
    a.balances = a.balances.iter().map(|b| strip(b)).collect();
    a
}

const NOOP: view::Actions = view::Actions {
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
    pin: |_, _| {},
    flip: |_| {},
    account: |_, _| {},
    provider: |_, _| {},
    tab: |_| {},
    limit: |_, _, _| {},
    update: crate::updates::ACTIONS,
};

fn card_view(c: &Card, _: &mut Cx<Card>) -> El {
    let ink = Ink::of(c.dark);
    col()
        .key("share-card")
        .w(360.0)
        .fill(ink.bg)
        .px(space::INSET)
        .py(12.0)
        .gap(space::ITEM)
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(headroom::kit::provider_badge(c.provider, 14.0, ink.ink))
                .child(hairline::label(c.provider.name(), hairline::ty::PROVIDER, ink.ink)),
        )
        .child(view::account_el::<Card>(&c.account, &ink, &NOOP))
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

/// Puts the RGBA image on the clipboard.
pub(crate) fn copy(w: u32, h: u32, rgba: Vec<u8>) -> Result<(), String> {
    let mut clip = arboard::Clipboard::new().map_err(|e| format!("open clipboard: {e}"))?;
    clip.set_image(arboard::ImageData {
        width: w as usize,
        height: h as usize,
        bytes: rgba.into(),
    })
    .map_err(|e| format!("copy share card ({w}x{h}) to the clipboard: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::TestCase;
    use hegel::generators as gs;

    // Requirement (Share screenshot: e-mails left out): no text of a shared card holds an e-mail.
    #[hegel::test(test_cases = 200)]
    fn a_shared_card_holds_no_email(tc: TestCase) {
        let name = tc.draw(gs::text().max_size(12));
        let a = AccountView {
            id: "claude:x".into(),
            label: format!("{name} me@example.com"),
            plan: Some(format!("Max for team@corp.io {name}")),
            notice: None,
            limits: Vec::new(),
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
            },
        };
        let c = card_account(&a);
        let text = format!("{} {:?} {:?}", c.label, c.plan, c.balances);
        assert!(!text.contains('@'), "{text}");
    }
}
