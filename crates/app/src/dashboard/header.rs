//! The Dashboard header: summary line, context line, range segments and Refresh.

use super::*;

/// Header summary and context line.
pub fn summary(input: &Input, rail: Option<&Rail>) -> (String, String) {
    let m = input.model;
    match &m.header {
        Header::FirstFetch => (view::FIRST_FETCH.into(), view::FIRST_FETCH_SUB.into()),
        Header::NoAccounts => (view::NO_ACCOUNTS.into(), String::new()),
        Header::Offline { since } => (
            "Offline".into(),
            match since {
                Some(t) => format!("Offline · values from {t}"),
                None => "Offline · no saved values yet".into(),
            },
        ),
        Header::Limits { over, .. } => {
            let total: usize = m
                .sections
                .iter()
                .flat_map(|s| &s.accounts)
                .filter(|a| a.notice.is_none())
                .map(|a| a.limits.iter().filter(|l| l.percent.is_some()).count())
                .sum();
            let title = if *over == 0 {
                view::all_under(m.thresholds)
            } else {
                format!("{over} of {total} limits over {}%", m.thresholds.warn())
            };
            let mut ctx = Vec::new();
            if let (Some(s), Some(top)) = (
                input.shown,
                input.shown.and_then(|s| metrics::ranked(s, input.now).first().copied()),
            ) {
                let (acct, w) = window_name(s, top.account, top.window);
                let mut t = format!("Tightest: {acct} {} at {}%", w.to_lowercase(), top.percent.round());
                let reset = match &s.accounts[top.account].status {
                    AccountStatus::Ok(r) => r.windows[top.window].resets_at,
                    _ => None,
                };
                if let Some(at) = reset.filter(|t| t.0 > input.now.0) {
                    t.push_str(&format!(", refills in {}", limits::countdown(at.0 - input.now.0)));
                }
                ctx.push(t);
            }
            for a in m
                .sections
                .iter()
                .flat_map(|s| s.accounts.iter().map(move |a| (s.provider, a)))
            {
                if matches!(a.1.notice, Some(Notice::LoginExpired { .. })) {
                    ctx.push(format!("{} {} needs a new login", a.0.name(), a.1.label));
                }
            }
            let _ = rail;
            (title, ctx.join(" · "))
        }
    }
}

pub(super) fn header_el<S: 'static>(input: &Input, rail: Option<&Rail>, ink: &Ink, actions: &Actions) -> El {
    let (title, sub) = summary(input, rail);
    let mut text_col = col()
        .key("dash-summary")
        .grow(1.0)
        .shrink()
        .gap(2.0)
        .child(label(title, ty::WINDOW_SUMMARY, ink.ink).key("dash-summary-title"));
    if !sub.is_empty() {
        text_col = text_col.child(
            label(sub, ty::BODY, ink.muted)
                .key("dash-summary-sub")
                .single_line()
                .truncate(),
        );
    }
    let refresh = if input.model.footer == "Updating…" {
        "Updating…"
    } else {
        "↻ Refresh"
    };
    let mut seg = row()
        .key("dash-range")
        .h(28.0)
        .px(2.0)
        .py(2.0)
        .radius(space::RADIUS_CONTROL)
        .fill(ink.btn);
    for r in Range::ALL {
        let on = r == input.range;
        let set = actions.set_range;
        let mut s = row()
            .key(format!("dash-range-{}", r.name()))
            .w(SEG_W)
            .h(24.0)
            .radius(5.0)
            .center()
            .role("button")
            .label(r.name())
            .child(label(r.name(), ty::SMALL, if on { ink.ink } else { ink.muted }).single_line())
            .on_press_tx(move |_: &mut S, _: &mut Tx| set(r));
        if on {
            s = s.fill(ink.raised);
        }
        seg = seg.child(s);
    }
    row()
        .key("dash-header")
        .w_full()
        .px(SECTION)
        .py(space::INSET)
        .gap(space::INSET)
        .items_center()
        .child(text_col)
        .child(seg)
        .child(row().w(REFRESH_W).justify_end().child(press::<S>(
            hairline::button_sm("dash-refresh", refresh, ink),
            actions.refresh,
        )))
}
