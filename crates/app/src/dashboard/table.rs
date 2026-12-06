//! The Dashboard's All limits table: one row per Usage Window with bar, pace, sparkline, refill and renewal.

use super::*;

pub(super) fn pace_color(pace: &str, ink: &Ink) -> rune::Color {
    if pace.ends_with("ahead") { ink.warn_t } else { ink.muted }
}

/// The shown Usage Window behind a table row, if its Account read.
pub(super) fn window_of<'a>(input: &'a Input, account: &str, i: usize) -> Option<&'a UsageWindow> {
    let a = input.shown?.accounts.iter().find(|a| a.id == account)?;
    match &a.status {
        AccountStatus::Ok(r) => r.windows.get(i),
        _ => None,
    }
}

pub(super) fn samples<'a>(input: &'a Input, account: &str, window: &str) -> &'a [history::Sample] {
    input
        .history
        .get(&(account.to_owned(), window.to_owned()))
        .map_or(&[], Vec::as_slice)
}

pub(super) fn sparkline(key: &str, peaks: &[Option<f64>], resets: &[usize], t: AlertThresholds, ink: &Ink) -> El {
    let mut r = row().key(key.to_owned()).w(COL_HIST).h(16.0).gap(2.0).items_end();
    for (i, p) in peaks.iter().enumerate() {
        let (h, color) = match p {
            Some(p) => (
                ((p / 100.0) * 16.0).clamp(1.0, 16.0) as f32,
                match Level::of(*p, t) {
                    Level::Normal => ink.muted,
                    l => ink.bar(l),
                },
            ),
            None => (1.0, ink.track),
        };
        if resets.contains(&i) {
            // A Window Reset in this span: a hairline before the bar.
            r = r.child(
                row()
                    .key(format!("{key}-r{i}"))
                    .w(1.0)
                    .h(16.0)
                    .ml(-1.5)
                    .mr(-0.5)
                    .fill(ink.ink.alpha(0.3)),
            );
        }
        r = r.child(row().key(format!("{key}-{i}")).w(5.0).h(h).radius(1.0).fill(color));
    }
    r
}

pub(super) fn limit_el<S: 'static>(
    input: &Input,
    account: &str,
    i: usize,
    l: &hairline::Limit,
    ink: &Ink,
    actions: &Actions,
) -> El {
    let key = &row_key(account, i);
    let series = window_of(input, account, i).map(|w| {
        let s = samples(input, account, &w.id);
        let now = input.now.0;
        match (input.range, day_starts(input.today)) {
            // 7 days: one bar per local day (docs/design.md, daily peaks), reset hairlines on the
            // same days.
            (Range::Week, Some(starts)) => history::downsample_at(s, &starts[..]),
            _ => history::downsample(s, now - input.range.secs(), now + 1, 7),
        }
    });
    let hist = match series {
        Some((p, r)) if p.iter().any(Option::is_some) => {
            sparkline(&format!("{key}-hist"), &p, &r, input.model.thresholds, ink)
        }
        _ => row().w(COL_HIST),
    };
    let selected = input.selected == Some((account, i));
    let level = l.level();
    let pct = match l.percent {
        Some(p) => format!("{}%", p.round()),
        None => "–".into(),
    };
    let r = row()
        .key(key.to_owned())
        .w_full()
        .h(30.0)
        .items_center()
        .gap(space::ROW_GAP)
        .child(
            label(l.label.clone(), ty::BODY, ink.ink)
                .key(format!("{key}-label"))
                .grow(1.0)
                .shrink()
                .pl(22.0)
                .single_line()
                .truncate(),
        )
        .child(row().w(COL_BAR).child(hairline::usage_bar(key, l, ink)))
        .child(
            label(
                pct,
                if level == Level::Critical {
                    ty::FIGURE_CRIT
                } else {
                    ty::FIGURE
                },
                ink.figure(level),
            )
            .key(format!("{key}-pct"))
            .w(COL_PCT)
            .align(Align::End)
            .single_line(),
        )
        .child(
            label(
                l.pace.clone().unwrap_or_default(),
                ty::BODY,
                pace_color(l.pace.as_deref().unwrap_or(""), ink),
            )
            .key(format!("{key}-pace"))
            .w(COL_PACE)
            .pl(space::ROW_GAP)
            .single_line(),
        )
        .child(hist)
        .child(
            label(l.reset.clone().unwrap_or_default(), ty::FIGURE, ink.muted)
                .key(format!("{key}-reset"))
                .w(COL_REFILL)
                .align(Align::End)
                .single_line(),
        )
        .child(row().w(COL_RENEWS));
    let r = if l.stale { r.opacity(hairline::STALE) } else { r };
    let r = if selected { r.fill(ink.sel) } else { r };
    let (f, id) = (actions.select, account.to_owned());
    // Focusable: Tab and Enter reach it, and the drawer hands focus back to it on close.
    r.role("button")
        .focusable(true)
        .label(l.a11y_label())
        .on_press_tx(move |_: &mut S, _: &mut Tx| f(if selected { None } else { Some((id.clone(), i)) }))
}

pub(super) fn account_el<S: 'static>(
    input: &Input,
    provider: ProviderId,
    a: &AccountView,
    ink: &Ink,
    actions: &Actions,
) -> El {
    let k = &a.id;
    let mut head = row()
        .key(format!("dash-acct-{k}"))
        .w_full()
        .h(34.0)
        .items_center()
        .gap(space::ITEM)
        .child(hairline::monogram(provider.name(), ink))
        .child(label(provider.name(), ty::PROVIDER, ink.ink).single_line())
        .child(
            label(a.label.clone(), ty::NAME, ink.ink)
                .single_line()
                .shrink()
                .truncate(),
        );
    if let Some(plan) = &a.plan {
        head = head.child(label(plan.clone(), ty::BODY, ink.muted).single_line());
    }
    if let Some(n) = a.reset_credits {
        let s = if n == 1 {
            "1 reset credit".to_owned()
        } else {
            format!("{n} reset credits")
        };
        head = head.child(
            label(s, ty::BODY, ink.muted)
                .key(format!("dash-acct-{k}-credits"))
                .pl(space::ITEM)
                .single_line(),
        );
    }
    match &a.notice {
        Some(Notice::LoginExpired { ago, sign_in, .. }) => {
            let line = match ago {
                Some(ago) => format!("⚠ Login expired {ago}"),
                None => "⚠ Login expired".to_owned(),
            };
            head = head.child(
                label(line, ty::BODY, ink.crit_t)
                    .key(format!("dash-acct-{k}-login"))
                    .pl(space::ITEM)
                    .single_line(),
            );
            if let Some(p) = *sign_in {
                let f = actions.sign_in;
                head = head.child(
                    hairline::button_sm(&format!("dash-acct-{k}-sign-in"), "Sign in", ink)
                        .on_press_tx(move |_: &mut S, _: &mut Tx| f(p)),
                );
            }
        }
        Some(Notice::Error { text, .. }) => {
            head = head.child(
                label(text.clone(), ty::SMALL, ink.crit_t)
                    .key(format!("dash-acct-{k}-error"))
                    .pl(space::ITEM)
                    .shrink()
                    .single_line()
                    .truncate(),
            );
        }
        None => {}
    }
    head = head.child(row().grow(1.0)).child(
        label(
            a.renews
                .as_deref()
                .map(|r| r.trim_start_matches("Renews ").to_owned())
                .unwrap_or_default(),
            ty::FIGURE,
            ink.muted,
        )
        .key(format!("dash-acct-{k}-renews"))
        .w(COL_RENEWS)
        .align(Align::End)
        .single_line(),
    );
    let mut c = col().key(format!("dash-acct-{k}-block")).w_full().child(head);
    for (i, l) in a.limits.iter().enumerate() {
        c = c
            .child(hairline::hairline(&format!("dash-acct-{k}-h{i}"), ink))
            .child(limit_el::<S>(input, k, i, l, ink, actions));
    }
    for (i, b) in a.balances.iter().enumerate() {
        c = c.child(hairline::hairline(&format!("dash-acct-{k}-hb{i}"), ink)).child(
            label(b.clone(), ty::BODY, ink.muted)
                .key(format!("dash-acct-{k}-b{i}"))
                .pl(22.0)
                .h(30.0),
        );
    }
    if a.notice.is_none() && a.limits.is_empty() && a.balances.is_empty() {
        c = c.child(
            label(view::NO_WINDOWS, ty::BODY, ink.muted)
                .key(format!("dash-acct-{k}-none"))
                .pl(22.0)
                .h(30.0),
        );
    }
    c
}

pub(super) fn column_head(range: Range, ink: &Ink) -> El {
    let h = |s: &str| label(s.to_owned(), ty::SMALL, ink.muted).single_line();
    row()
        .key("dash-cols")
        .w_full()
        .h(28.0)
        .items_center()
        .gap(space::ROW_GAP)
        .child(h("Limit").grow(1.0))
        .child(h("Used").w(COL_BAR + COL_PCT + space::ROW_GAP))
        .child(h("Pace").w(COL_PACE).pl(space::ROW_GAP))
        .child(h(&format!("Last {}", range.name())).w(COL_HIST + 20.0).mr(-20.0))
        .child(h("Refills").w(COL_REFILL).align(Align::End))
        .child(h("Renews").w(COL_RENEWS).align(Align::End))
}

pub(super) fn skeleton_rows(ink: &Ink) -> El {
    let mut c = col().key("dash-skeleton").w_full().gap(0.0);
    for i in 0..6 {
        c = c.child(
            row()
                .key(format!("dash-skel-{i}"))
                .w_full()
                .h(30.0)
                .items_center()
                .gap(space::ROW_GAP)
                .child(
                    row()
                        .grow(1.0)
                        .pl(22.0)
                        .child(hairline::skeleton(&format!("dash-skel-{i}-l"), 90.0, 10.0, ink)),
                )
                .child(row().w(COL_BAR).h(4.0).radius(2.0).fill(ink.track))
                .child(hairline::skeleton(
                    &format!("dash-skel-{i}-p"),
                    COL_PCT - 8.0,
                    10.0,
                    ink,
                ))
                .child(row().w(COL_PACE).pl(space::ROW_GAP).child(hairline::skeleton(
                    &format!("dash-skel-{i}-pace"),
                    60.0,
                    10.0,
                    ink,
                )))
                .child(row().w(COL_REFILL).justify_end().child(hairline::skeleton(
                    &format!("dash-skel-{i}-r"),
                    52.0,
                    10.0,
                    ink,
                )))
                .child(row().w(COL_RENEWS)),
        );
    }
    c
}

pub(super) fn table<S: 'static>(input: &Input, ink: &Ink, actions: &Actions) -> El {
    let m = input.model;
    let mut c = col()
        .key("dash-table")
        .grow(1.0)
        .shrink()
        .h_full()
        .px(SECTION)
        .pt(SECTION)
        .pb(SECTION)
        .scroll(ScrollSpec::default())
        .child(
            label("All limits", ty::PROVIDER, ink.ink)
                .key("dash-all-limits")
                .pb(6.0),
        )
        .child(column_head(input.range, ink))
        .child(hairline::hairline("dash-cols-hair", ink));
    match m.header {
        Header::FirstFetch => c = c.child(skeleton_rows(ink)),
        Header::NoAccounts => {
            c = c.child(
                col()
                    .key("dash-empty")
                    .w_full()
                    .py(48.0)
                    .gap(4.0)
                    .items_center()
                    .child(label(view::NO_ACCOUNTS, ty::SUMMARY, ink.ink))
                    .child(label(view::NO_ACCOUNTS_SUB, ty::BODY, ink.muted))
                    .child(row().pt(8.0).child(press::<S>(
                        view::add_account_button("dash-add-account", ink),
                        actions.add_account,
                    ))),
            )
        }
        _ => {}
    }
    for s in &m.sections {
        for a in &s.accounts {
            c = c
                .child(account_el::<S>(input, s.provider, a, ink, actions))
                .child(hairline::hairline(&format!("dash-sep-{}", a.id), ink));
        }
    }
    c
}
