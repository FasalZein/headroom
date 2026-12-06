//! Pin, hide and section-setting semantics of the popup model (review chunk B/C P1s).

use super::{Header, Input, limit_index, model, unified_prefs, without_hidden_limits};
use headroom_core::display::DisplayPrefs;
use headroom_core::{
    AccountId, AccountSnapshot, AccountSource, AccountStatus, AlertThresholds, LimitPref, Percent, ProviderId,
    Snapshot, UnixTime, UsageReport, UsageWindow,
};
use hegel::TestCase;
use hegel::generators as gs;

const NOW: i64 = 1_800_000_000;

fn window(id: &str, pct: f64, reset_in: i64, duration: u64) -> UsageWindow {
    UsageWindow {
        id: id.into(),
        label: format!("Label-{id}"),
        percent_used: Percent::clamped(pct).expect("finite"),
        resets_at: Some(UnixTime(NOW + reset_in)),
        duration_secs: Some(duration),
    }
}

fn account(id: &str, provider: ProviderId, windows: Vec<UsageWindow>) -> AccountSnapshot {
    AccountSnapshot {
        id: id.into(),
        provider,
        source: AccountSource::Detected,
        label: format!("name-{id}"),
        status: AccountStatus::Ok(UsageReport {
            reset_credits: None,
            subscription: None,
            balances: Vec::new(),
            windows,
        }),
    }
}

fn input<'a>(
    snapshot: &'a Snapshot,
    pinned: &'a [String],
    limit_prefs: &'a [LimitPref],
    use_it_or_lose_it: bool,
) -> Input<'a> {
    Input {
        snapshot: Some(snapshot),
        last_ok: &[],
        retry_at: &|_| None,
        broken_since: &|_| None,
        reading: false,
        interval_secs: 300,
        order: &[ProviderId::Claude, ProviderId::Codex],
        now: UnixTime(NOW),
        h24: true,
        sign_in: &[],
        thresholds: AlertThresholds::DEFAULT,
        prefs: DisplayPrefs::default(),
        pinned,
        limit_prefs,
        use_it_or_lose_it,
        merged: &[],
    }
}

fn pref(account: &str, window: &str, pinned: bool, hidden: bool) -> LimitPref {
    LimitPref {
        account: AccountId::new(account),
        window: window.into(),
        pinned,
        hidden,
    }
}

// Requirement (docs/spec.md:265 "Use it or lose it ... off unless its setting is on"): a lightly used
// weekly limit that refills within 24 hours is listed under that section exactly when the setting
// is on, whatever else the board shows.
#[hegel::test(test_cases = 200)]
fn use_it_or_lose_it_section_follows_its_setting(tc: TestCase) {
    let on = tc.draw(gs::booleans());
    let pct = tc.draw(gs::floats::<f64>().min_value(0.0).max_value(40.0));
    let reset_in = tc.draw(gs::integers::<i64>().min_value(60).max_value(23 * 3600));
    let snapshot = Snapshot {
        taken_at: UnixTime(NOW),
        accounts: vec![account(
            "codex:a",
            ProviderId::Codex,
            vec![window("weekly", pct, reset_in, 7 * 86_400)],
        )],
    };
    let m = model(&input(&snapshot, &[], &[], on));
    let listed = m.priority.sections.iter().any(|s| s.title == "Use it or lose it");
    assert_eq!(listed, on, "{:?}", m.priority.sections);
}

// Requirement (review P1 view/model.rs:197; upstream "A metric: Pin or Unpin, and Hide"): a limit
// pinned on its own shows as pinned on its Priority row, so that row's menu offers Unpin; an
// unpinned limit's row offers Pin.
#[hegel::test(test_cases = 200)]
fn priority_rows_carry_each_limits_own_pin(tc: TestCase) {
    let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let pins: Vec<bool> = (0..n).map(|_| tc.draw(gs::booleans())).collect();
    let windows: Vec<UsageWindow> = (0..n).map(|k| window(&format!("w{k}"), 90.0, 3600, 18_000)).collect();
    let snapshot = Snapshot {
        taken_at: UnixTime(NOW),
        accounts: vec![account("claude:a", ProviderId::Claude, windows)],
    };
    let prefs: Vec<LimitPref> = pins
        .iter()
        .enumerate()
        .filter(|(_, p)| **p)
        .map(|(k, _)| pref("claude:a", &format!("w{k}"), true, false))
        .collect();
    let m = model(&input(&snapshot, &[], &prefs, false));
    let rows: Vec<_> = m.priority.sections.iter().flat_map(|s| &s.rows).collect();
    assert_eq!(rows.len(), n, "{:?}", m.priority.sections);
    for r in rows {
        let k: usize = r.limit.window_id[1..].parse().expect("index");
        assert_eq!(r.limit.pinned, pins[k], "{}", r.limit.window_id);
    }
}

// Requirement (review P1 view/model.rs:431/433, b3dad28 "hidden limits leave both tabs"): the popup
// summary counts and names only limits the user did not hide.
#[hegel::test(test_cases = 300)]
fn summary_skips_hidden_limits(tc: TestCase) {
    let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let drawn: Vec<(f64, i64, bool)> = (0..n)
        .map(|_| {
            (
                tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0)),
                tc.draw(gs::integers::<i64>().min_value(60).max_value(86_400)),
                tc.draw(gs::booleans()),
            )
        })
        .collect();
    let windows = drawn
        .iter()
        .enumerate()
        .map(|(k, (p, r, _))| window(&format!("w{k}"), *p, *r, 7 * 86_400))
        .collect();
    let snapshot = Snapshot {
        taken_at: UnixTime(NOW),
        accounts: vec![account("claude:a", ProviderId::Claude, windows)],
    };
    let prefs: Vec<LimitPref> = drawn
        .iter()
        .enumerate()
        .filter(|(_, d)| d.2)
        .map(|(k, _)| pref("claude:a", &format!("w{k}"), false, true))
        .collect();
    let m = model(&input(&snapshot, &[], &prefs, false));
    let warn = f64::from(AlertThresholds::DEFAULT.warn());
    let want_over = drawn.iter().filter(|d| !d.2 && d.0 >= warn).count();
    let soonest = drawn
        .iter()
        .enumerate()
        .filter(|(_, d)| !d.2)
        .min_by_key(|(_, d)| d.1)
        .map(|(k, _)| k);
    match m.header {
        Header::Limits { over, next_refill } => {
            assert_eq!(over, want_over, "{drawn:?}");
            match soonest {
                Some(k) => {
                    let line = next_refill.expect("a refill");
                    assert!(line.contains(&format!("label-w{k}")), "{line} {drawn:?}");
                }
                None => assert_eq!(next_refill, None),
            }
        }
        h => panic!("header {h:?}"),
    }
}

static TAB_PICKS: std::sync::Mutex<Vec<headroom_core::display::DefaultTab>> = std::sync::Mutex::new(Vec::new());

fn priority_view(p: &super::Priority, _: &mut rune::Cx<super::Priority>) -> rune::El {
    let mut actions = crate::share::NOOP;
    actions.tab = |t| TAB_PICKS.lock().expect("picks").push(t);
    actions.fix = |id| FIX_PICKS.lock().expect("picks").push(id.to_owned());
    super::priority_el::<super::Priority>(p, &headroom::hairline::Ink::of(false), &actions, true)
}

// Requirement (review P1 view/popup.rs:474; design.md "Login expired ... Sign in"): when no account
// could be read, Priority still draws its Needs attention notices, and "Fix in All usage" switches
// the popup to All usage, where each notice has its Sign in / Try again action.
#[test]
fn fix_button_opens_all_usage_even_when_nothing_could_be_read() {
    let _one = FIX_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let p = super::Priority {
        sections: Vec::new(),
        all_clear: false,
        notices: vec![("codex:a".into(), "Codex".into(), "login expired".into())],
        used_up: Vec::new(),
        empty: Some("No account could be read."),
    };
    let mut rt = rune::Runtime::new(p, priority_view, (360.0, 800.0), rune::Env::new(false, 1.0));
    rt.frame(0.0);
    assert!(rt.presented("pri-empty").is_some());
    assert!(
        rt.presented("pri-note-0").is_some(),
        "the notice shows under the placeholder"
    );
    FIX_PICKS.lock().expect("picks").clear();
    rt.click("pri-note-fix");
    assert_eq!(*FIX_PICKS.lock().expect("picks"), ["codex:a"]);
}

static FIX_PICKS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// The Fix tests share FIX_PICKS: one at a time.
static FIX_SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

// Requirement (review C popup.rs:494; upstream dashboard.md "Fix opens the account's page"): with a
// healthy pinned limit and two broken Accounts (indistinguishable names under Privacy Mode), each
// notice's Fix opens All usage at its own Account, and the page claims no "No account could be read".
#[test]
fn each_notice_fix_targets_its_own_account() {
    let _one = FIX_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let p = super::Priority {
        sections: Vec::new(),
        all_clear: false,
        notices: vec![
            ("codex:a".into(), "Codex •••".into(), "login expired".into()),
            ("codex:b".into(), "Codex •••".into(), "login expired".into()),
        ],
        used_up: Vec::new(),
        empty: None,
    };
    let mut rt = rune::Runtime::new(p, priority_view, (360.0, 800.0), rune::Env::new(false, 1.0));
    rt.frame(0.0);
    FIX_PICKS.lock().expect("picks").clear();
    rt.click("pri-note-fix-1");
    rt.click("pri-note-fix");
    assert_eq!(*FIX_PICKS.lock().expect("picks"), ["codex:b", "codex:a"]);
}

// Requirement (review P1 dashboard/table.rs:243; design.md:154 focus returns to the row): a selection
// kept by window id resolves, after other limits are hidden, to the same limit's new row, or to
// nothing when that limit itself was hidden.
#[hegel::test(test_cases = 200)]
fn selection_follows_its_limit_after_hides(tc: TestCase) {
    let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(5));
    let k = tc.draw(gs::integers::<usize>().min_value(0).max_value(n - 1));
    let hidden: Vec<bool> = (0..n).map(|_| tc.draw(gs::booleans())).collect();
    let windows = (0..n).map(|j| window(&format!("w{j}"), 10.0, 3600, 18_000)).collect();
    let snapshot = Snapshot {
        taken_at: UnixTime(NOW),
        accounts: vec![account("claude:a", ProviderId::Claude, windows)],
    };
    let prefs: Vec<LimitPref> = (0..n)
        .filter(|j| hidden[*j])
        .map(|j| pref("claude:a", &format!("w{j}"), false, true))
        .collect();
    let m = model(&input(&snapshot, &[], &prefs, false));
    let want = (!hidden[k]).then(|| (0..k).filter(|j| !hidden[*j]).count());
    let got = limit_index(&m, "claude:a", &format!("w{k}"));
    assert_eq!(got, want, "{hidden:?}");
    if let Some(i) = got {
        assert_eq!(m.sections[0].accounts[0].limits[i].window_id, format!("w{k}"));
    }
}

// Requirement (review P1 view/model.rs:315, popup.rs:474; spec:267 "masks every Account name"): with
// Privacy Mode on, a disabled or unreadable Account's notice and its Priority reason keep the
// status words but show neither its name nor any e-mail; off, they show the provider's text.
#[hegel::test(test_cases = 200)]
fn privacy_mode_redacts_notice_text_but_keeps_the_reason(tc: TestCase) {
    let privacy = tc.draw(gs::booleans());
    let disabled = tc.draw(gs::booleans());
    let name = tc.draw(
        gs::text()
            .alphabet("ABCDEFGHIJKLMNOPQRSTUVWXYZ")
            .min_size(3)
            .max_size(8),
    );
    let reason = format!("auth file /hub/{name}.json of {name}@corp.io is switched off");
    let mut a = account("codex:hub", ProviderId::Codex, Vec::new());
    a.label = name.clone();
    a.status = if disabled {
        AccountStatus::Disabled { reason: reason.clone() }
    } else {
        AccountStatus::Unreadable(headroom_core::DetectionError {
            provider: ProviderId::Codex,
            source: format!("/home/{name}/.codex/auth.json").into(),
            reason: reason.clone(),
        })
    };
    let snapshot = Snapshot {
        taken_at: UnixTime(NOW),
        accounts: vec![a],
    };
    let mut inp = input(&snapshot, &[], &[], false);
    inp.prefs.privacy_mode = privacy;
    let m = model(&inp);
    let notice = match &m.sections[0].accounts[0].notice {
        Some(super::Notice::Error { text, .. }) => text.clone(),
        n => panic!("notice {n:?}"),
    };
    let why = m
        .priority
        .notices
        .first()
        .map(|(_, _, why)| why.clone())
        .unwrap_or_default();
    for text in [&notice, &why] {
        assert!(text.contains("is switched off"), "{text}");
        assert_eq!(text.contains(&name), !privacy, "{text}");
        assert_eq!(text.contains('@'), !privacy, "{text}");
    }
}

// Requirement (review P1 dashboard/shown.rs:35; spec:265 "Pins are Pinned Accounts"; upstream "Pin and
// Hide on a unified row act on every account's copy"): with Unify on, a limit hidden on every member
// leaves the merged card, a member's pin (whole Account or one limit) pins the merged card or its
// limit, and nothing is pinned when no member is.
#[hegel::test(test_cases = 200)]
fn merged_cards_keep_member_pins_and_hides(tc: TestCase) {
    let members = ["claude:a", "claude:b"];
    let hidden_on: Vec<bool> = members.iter().map(|_| tc.draw(gs::booleans())).collect();
    let account_pin: Vec<bool> = members.iter().map(|_| tc.draw(gs::booleans())).collect();
    let limit_pin: Vec<bool> = members.iter().map(|_| tc.draw(gs::booleans())).collect();
    let listed = Snapshot {
        taken_at: UnixTime(NOW),
        accounts: members
            .iter()
            .map(|id| {
                account(
                    id,
                    ProviderId::Claude,
                    vec![
                        window("five", 30.0, 3600, 18_000),
                        window("week", 50.0, 7200, 7 * 86_400),
                    ],
                )
            })
            .collect(),
    };
    let mut prefs: Vec<LimitPref> = Vec::new();
    for (i, id) in members.iter().enumerate() {
        if hidden_on[i] {
            prefs.push(pref(id, "five", false, true));
        }
        if limit_pin[i] {
            prefs.push(pref(id, "week", true, false));
        }
    }
    let pinned: Vec<String> = members
        .iter()
        .zip(&account_pin)
        .filter(|(_, p)| **p)
        .map(|(id, _)| (*id).to_owned())
        .collect();
    let mut display = DisplayPrefs::default();
    display.unify.claude = true;
    let visible = without_hidden_limits(&listed, &prefs);
    let shown = crate::dashboard::displayed(&visible, &display, &pinned, UnixTime(NOW));
    assert_eq!(shown.accounts.len(), 1, "{shown:?}");
    let card = &shown.accounts[0];
    let AccountStatus::Ok(r) = &card.status else {
        panic!("merged card read")
    };
    let has_five = r.windows.iter().any(|w| w.id == "five");
    assert_eq!(has_five, !hidden_on.iter().all(|h| *h), "{:?}", r.windows);
    let (pins, limit) = unified_prefs(&visible, &shown, &pinned, &prefs);
    assert_eq!(pins.contains(&card.id), account_pin.iter().any(|p| *p));
    let week_pinned = limit
        .iter()
        .any(|p| p.account.as_str() == card.id && p.window == "week" && p.pinned);
    assert_eq!(week_pinned, limit_pin.iter().any(|p| *p));
    // Priority puts the merged card's pinned limit under Pinned.
    let mut inp = input(&shown, &pins, &limit, false);
    inp.prefs = display;
    let m = model(&inp);
    let pinned_rows = m
        .priority
        .sections
        .iter()
        .find(|s| s.title == "Pinned")
        .map_or(0, |s| s.rows.len());
    let any_pin = account_pin.iter().any(|p| *p) || limit_pin.iter().any(|p| *p);
    assert_eq!(pinned_rows > 0, any_pin, "{:?}", m.priority.sections);
}

// Requirement (docs/spec.md:268 "A merged card is no stored Account"; review chunk B closure P1
// view/model.rs:439): only a card Unify Accounts made is a merged card. A stored Account whose id
// reads like one (`openrouter:unified`, `codex:unified`) keeps its own Account menu (Rename, Pin,
// Remove for a signed-in one), with Unify on or off, read or failed, next to a real merged card.
#[hegel::test(test_cases = 300)]
fn only_unify_makes_a_merged_card(tc: TestCase) {
    let mut accounts = Vec::new();
    for (i, p) in [ProviderId::Claude, ProviderId::Codex, ProviderId::OpenRouter]
        .into_iter()
        .enumerate()
    {
        let n = tc.draw(gs::integers::<usize>().max_value(3));
        for j in 0..n {
            let id = if j == 0 && tc.draw(gs::booleans()) {
                format!("{}:unified", p.key())
            } else {
                format!("{}:acct{i}{j}", p.key())
            };
            let mut a = account(&id, p, vec![window("week", 10.0, 3_600, 604_800)]);
            a.source = AccountSource::SignedIn;
            if tc.draw(gs::booleans()) {
                a.status = AccountStatus::Failed(headroom_core::ProviderError::Network {
                    provider: p,
                    url: "https://example.invalid".into(),
                    reason: "offline".into(),
                });
            }
            accounts.push(a);
        }
    }
    let listed = Snapshot {
        taken_at: UnixTime(NOW),
        accounts,
    };
    let mut display = DisplayPrefs::default();
    display.unify.claude = tc.draw(gs::booleans());
    display.unify.codex = tc.draw(gs::booleans());
    let shown = crate::dashboard::displayed(&listed, &display, &[], UnixTime(NOW));
    let merged = crate::dashboard::merged_ids(&listed, &shown);
    let m = model(&Input {
        prefs: display,
        merged: &merged,
        order: &[ProviderId::Claude, ProviderId::Codex, ProviderId::OpenRouter],
        ..input(&shown, &[], &[], false)
    });
    for (stored, a) in m
        .sections
        .iter()
        .flat_map(|s| s.accounts.iter())
        .map(|a| (listed.accounts.iter().any(|l| l.id == a.id), a))
    {
        // The oracle: a card is merged exactly when Unify made it, which the test counts itself.
        assert_eq!(a.menu.merged, !stored, "{}: {:?}", a.id, a.menu);
        assert_eq!(
            a.menu.removable, stored,
            "{}: a stored signed-in Account can be removed",
            a.id
        );
    }
    // Each Provider with Unify on and two or more read Accounts has exactly one merged card.
    for p in [ProviderId::Claude, ProviderId::Codex] {
        let read = listed
            .accounts
            .iter()
            .filter(|a| a.provider == p && matches!(a.status, AccountStatus::Ok(_)))
            .count();
        let cards = shown
            .accounts
            .iter()
            .filter(|a| a.provider == p && merged.contains(&a.id))
            .count();
        assert_eq!(cards, usize::from(display.unify.unifies(p) && read >= 2), "{p:?}");
    }
}

// Requirement (Privacy Mode hides names/e-mails in everything Headroom shows; review C
// view/model.rs:336): through the live path (dashboard::displayed, then the view model), a
// provider window label, plan and balance holding an Account's name or e-mail, and a disabled
// reason naming another Account (a different stable id), never reach the painted model while
// Privacy Mode is on; off, they are shown unchanged. Oracle: the raw names drawn here, searched
// for in the model's Debug text (every painted string).
#[hegel::test(test_cases = 200)]
fn privacy_scrubs_provider_text_through_the_live_path(tc: TestCase) {
    // Letters the rest of the model's text never holds in a row, so a match is the name itself.
    let user = tc.draw(gs::text().alphabet("qjz").min_size(3).max_size(8));
    let other = tc.draw(gs::text().alphabet("QJZ").min_size(3).max_size(8));
    let privacy = tc.draw(gs::booleans());
    let email = format!("{user}@example.com");
    let mut a = account("claude:a", ProviderId::Claude, Vec::new());
    a.label = email.clone();
    let mut w = window("week", 40.0, 3600, 7 * 86_400);
    w.label = format!("Weekly scope of {email}");
    a.status = AccountStatus::Ok(UsageReport {
        reset_credits: None,
        subscription: Some(format!("Team {other}")),
        balances: vec![headroom_core::Balance {
            id: "b".into(),
            label: format!("{other} credits"),
            remaining_usd: 3.0,
            limit_usd: None,
        }],
        windows: vec![w],
    });
    let mut b = account("codex:hub-7", ProviderId::Codex, Vec::new());
    b.label = other.clone();
    b.status = AccountStatus::Disabled {
        reason: format!("the auth file of {other} is switched off"),
    };
    let listed = Snapshot {
        taken_at: UnixTime(NOW),
        accounts: vec![a, b],
    };
    let display = DisplayPrefs {
        privacy_mode: privacy,
        ..DisplayPrefs::default()
    };
    let shown = crate::dashboard::displayed(&listed, &display, &[], UnixTime(NOW));
    let mut inp = input(&shown, &[], &[], false);
    inp.prefs = display;
    let text = format!("{:?} {:?}", model(&inp), shown);
    if privacy {
        assert!(
            !text.contains(&user) && !text.contains(&other) && !text.contains('@'),
            "{text}"
        );
    } else {
        assert!(text.contains(&email) && text.contains(&format!("Team {other}")));
    }
}

// Requirement (review C settings.rs:211; spec Account menu "Sign in again" / "Replace key…"): an
// Account signed in inside Headroom offers Replace key… exactly when its Provider signs in with an
// API key (OpenRouter, Ollama, Z.ai, listed here independently), and Sign in again for every
// browser or device-code Provider (Devin, Amp, Muse and OpenCode included).
#[test]
fn signed_in_accounts_offer_the_relogin_of_their_providers_kind() {
    use headroom::interact::Relogin;
    let all = [
        ProviderId::Codex,
        ProviderId::Cursor,
        ProviderId::Copilot,
        ProviderId::Ollama,
        ProviderId::OpenRouter,
        ProviderId::Zai,
        ProviderId::Claude,
        ProviderId::Grok,
        ProviderId::Amp,
        ProviderId::Muse,
        ProviderId::OpenCode,
        ProviderId::Devin,
    ];
    for p in all {
        let mut a = account(&format!("{}:x", p.key()), p, vec![window("w", 10.0, 3600, 86_400)]);
        a.source = AccountSource::SignedIn;
        let snap = Snapshot {
            taken_at: UnixTime(NOW),
            accounts: vec![a],
        };
        let mut inp = input(&snap, &[], &[], false);
        inp.order = &all;
        let m = model(&inp);
        let view = m.sections.iter().flat_map(|s| &s.accounts).next().expect("listed");
        let want = if matches!(p, ProviderId::OpenRouter | ProviderId::Ollama | ProviderId::Zai) {
            Relogin::ReplaceKey
        } else {
            Relogin::SignIn
        };
        assert_eq!(view.menu.relogin, want, "{p:?}");
    }
}

// Requirement (review C view/model.rs:68, upgrade residue): a store written by the old popup holds
// a hide and a pin on the merged card's own id (codex:unified), which no Settings row can undo.
// They are ignored: the merged card shows its limit and is not pinned, as with an empty store.
// A real Account whose id merely ends in ":unified" keeps its own choices.
#[test]
fn old_merged_card_choices_are_ignored() {
    let listed = Snapshot {
        taken_at: UnixTime(NOW),
        accounts: ["codex:a", "codex:b"]
            .iter()
            .map(|id| account(id, ProviderId::Codex, vec![window("week", 50.0, 7200, 7 * 86_400)]))
            .collect(),
    };
    let mut display = DisplayPrefs::default();
    display.unify.codex = true;
    let shown = crate::dashboard::displayed(&listed, &display, &[], UnixTime(NOW));
    let old = vec![
        pref("codex:unified", "week", false, true),
        pref("openrouter:x:unified", "w", true, false),
    ];
    let old_pins = vec!["codex:unified".to_owned()];
    let (pins, limit) = unified_prefs(&listed, &shown, &old_pins, &old);
    let (fresh_pins, fresh_limit) = unified_prefs(&listed, &shown, &[], &old[1..]);
    assert_eq!(pins, fresh_pins);
    assert_eq!(limit, fresh_limit);
    let mut inp = input(&shown, &pins, &limit, false);
    inp.prefs = display;
    let m = model(&inp);
    let card = m
        .sections
        .iter()
        .flat_map(|s| &s.accounts)
        .find(|a| a.id == "codex:unified")
        .expect("card");
    assert_eq!(card.limits.len(), 1, "the old hide is ignored");
    assert!(limit.iter().any(|p| p.account.as_str() == "openrouter:x:unified"));
}
