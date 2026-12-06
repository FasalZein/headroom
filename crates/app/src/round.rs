//! One refresh round: the Provider clients, start_round, publish (store, feed, notifications, trays, windows) and the Reset Credit hooks.

use super::*;

/// The Reset Credit worker's view of the app (reset_spend). The store lock is held only to copy
/// or write rows, never across a network call or a keychain read.
pub(super) fn spend_hooks() -> reset_spend::Hooks {
    fn with_store<T>(f: impl FnOnce(&Store) -> Result<T, headroom_core::StoreError>) -> Result<T, String> {
        match lock(&ctx().store).as_ref() {
            Some(s) => f(s).map_err(|e| e.to_string()),
            None => Err("no state store".into()),
        }
    }
    reset_spend::Hooks {
        changed: |focus| {
            ctx().app.update(move |_, tx| {
                if let Some(k) = focus {
                    tx.focus_when_shown(k, true);
                }
            })
        },
        read_again: || start_round(Trigger::RefreshNow),
        login: |id| {
            let records = with_store(Store::accounts)?;
            // The hub URL under the store lock; its key from the keychain after the lock is dropped.
            let hub = with_store(Store::proxy_hub).and_then(|h| headroom_core::proxy_hub::with_key(h, &system_store()));
            let http = DirectTransport::new();
            reset_spend::resolve(id, &claude(), &codex(), &records, hub, &system_store(), &http, now())
        },
        http: || Box::new(DirectTransport::new()),
        now,
        stored: |id| {
            with_store(Store::pending_spends).map(|all| all.into_iter().find(|(a, _)| a.as_str() == id).map(|(_, p)| p))
        },
        store_pending: |id, p| with_store(|s| s.put_pending_spend(&AccountId::new(id), p)),
        clear_pending: |id| with_store(|s| s.clear_pending_spend(&AccountId::new(id))),
    }
}

pub(super) fn codex() -> CodexProvider {
    let provider = CodexProvider::from_env();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_CODEX_BASE_URL") {
        Ok(url) => provider.with_base_url(url),
        Err(_) => provider,
    };
    provider
}

pub(super) fn cursor() -> CursorProvider {
    let provider = CursorProvider::from_env();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_CURSOR_BASE_URL") {
        Ok(url) => provider.with_base_urls(url.clone(), url),
        Err(_) => provider,
    };
    provider
}

pub(super) fn openrouter() -> OpenRouterProvider {
    let provider = OpenRouterProvider::from_env();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_OPENROUTER_BASE_URL") {
        Ok(url) => provider.with_base_url(url),
        Err(_) => provider,
    };
    provider
}

pub(super) fn grok() -> GrokProvider {
    let provider = GrokProvider::from_env();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_GROK_BILLING_URL") {
        Ok(url) => provider.with_billing_url(url),
        Err(_) => provider,
    };
    provider
}

pub(crate) fn opencode() -> OpenCodeProvider {
    let provider = OpenCodeProvider::new();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_OPENCODE_BASE_URL") {
        Ok(url) => provider.with_base_url(url),
        Err(_) => provider,
    };
    provider
}

pub(super) fn claude() -> ClaudeProvider {
    let provider = ClaudeProvider::from_env();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_CLAUDE_BASE_URL") {
        Ok(url) => provider.with_base_url(url),
        Err(_) => provider,
    };
    provider
}

pub(super) fn devin() -> DevinProvider {
    let provider = DevinProvider::from_env();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_DEVIN_BASE_URL") {
        Ok(url) => provider.with_server(url),
        Err(_) => provider,
    };
    provider
}

/// The Usage Feed file in the OS app data directory (docs/usage-feed.md). `RUNE_DIRS_ROOT` moves
/// it, for isolated runs.
pub(super) fn feed_path() -> Option<std::path::PathBuf> {
    rune::dirs::AppDirs::new(BUNDLE_ID).map(|d| headroom_feed::path_in(d.data()))
}

/// Writes the Usage Feed for `snapshot` with the state store's Renewal Dates and last successful
/// reads (`stored`); a failure is logged and the popup keeps working.
pub(super) fn write_feed(snapshot: &Snapshot, stored: &headroom_feed::Stored) {
    let Some(path) = feed_path() else {
        eprintln!("headroom: usage feed not written: no home folder to put the app data directory in");
        return;
    };
    let result = headroom_feed::Feed::with_store(snapshot, stored, now())
        .map_err(|e| e.to_string())
        .and_then(|feed| headroom_feed::write(&path, &feed).map_err(|e| e.to_string()));
    match result {
        Ok(()) => eprintln!("headroom: usage feed written to {}", path.display()),
        Err(e) => eprintln!("headroom: usage feed not written: {e}"),
    }
}

/// Starts one refresh round off the UI thread. Each Account's lifecycle decides whether it is
/// read: a second round joins a read already in flight instead of sending another.
pub(super) fn start_round(trigger: Trigger) {
    let c = ctx();
    eprintln!("headroom: refresh ({trigger:?})");
    c.app.update(|s, _| s.reading += 1);
    std::thread::spawn(move || {
        let codex = codex();
        let cursor = cursor();
        let copilot = CopilotProvider::from_env();
        let openrouter = openrouter();
        let claude = claude();
        let grok = grok();
        let opencode = opencode();
        let devin = devin();
        let providers: [&dyn Provider; 8] = [
            &codex,
            &cursor,
            &copilot,
            &openrouter,
            &claude,
            &grok,
            &opencode,
            &devin,
        ];
        let http = DirectTransport::new();
        let signed_in = lock(&c.store).as_ref().map(signed_in_accounts).unwrap_or_default();
        let (amp, muse) = (device_sign_in::amp(), device_sign_in::muse());
        let signed_openrouter = OpenRouterProvider::with_env_key(None);
        #[cfg(feature = "test-endpoints")]
        let signed_openrouter = match std::env::var("HEADROOM_OPENROUTER_BASE_URL") {
            Ok(url) => signed_openrouter.with_base_url(url),
            Err(_) => signed_openrouter,
        };
        let readers = headroom::signed_in::Readers {
            claude: &claude,
            cursor: &cursor,
            openrouter: &signed_openrouter,
            codex: &codex,
            amp: &amp,
            grok: &grok,
            devin: &devin,
            muse: &muse,
            opencode: &opencode,
        };
        let secrets = system_store();
        let refresher = headroom::signed_in::refresher();
        let signed = headroom::signed_in::reads(&signed_in, &readers, &http, &secrets, refresher, &now);
        let relayed: [&dyn Provider; 3] = [&claude, &codex, &grok];
        let hub = || {
            // The hub row under the store lock, its key after it is dropped (a keychain read can
            // wait on a prompt, and the UI thread takes the same lock).
            let row = lock(&c.store)
                .as_ref()
                .map_or(Ok(None), |s| s.proxy_hub().map_err(|e| e.to_string()));
            let hub = row.and_then(|h| headroom_core::proxy_hub::with_key(h, &system_store()));
            headroom::hub::reads(hub, &c.engine, &relayed, &http, trigger, &now)
        };
        let built = refresh::round(&c.engine, &providers, signed, &http, trigger, &now, &hub);
        publish(built);
    });
}

/// Hands a round's Snapshot to the Usage Feed, the state store, the tray text and the popup,
/// unless a newer round already published.
pub(super) fn publish(built: Built) {
    let c = ctx();
    let mut published = lock(&c.published);
    if built.generation <= *published {
        c.app.update(|s, _| s.reading = s.reading.saturating_sub(1));
        return;
    }
    *published = built.generation;
    let mut snapshot = built.snapshot;
    let mut hidden = Vec::new();
    let mut renewals = Vec::new();
    let mut schedules = Vec::new();
    let mut stored = headroom_feed::Stored::default();
    // One store lock scope from the read's write to the notifications, so a Remove lands either
    // before it (the Account is in none of them) or after it (the next round drops it).
    if let Some(store) = lock(&c.store).as_ref() {
        // The read is stored first, so the feed's last successful read times include this one and
        // a Detected label that changed is stored before the stored labels apply.
        match store.record_read(&snapshot) {
            Ok(()) => eprintln!("headroom: stored Snapshot taken at {}", snapshot.taken_at.0),
            Err(e) => eprintln!("headroom: {e}"),
        }
        // Stored labels (Rename) everywhere, and no signed-in Account removed while this round
        // read it (record_read left those out of the store too).
        match store.accounts() {
            Ok(accounts) => snapshot = view::as_stored(snapshot, &accounts),
            Err(e) => eprintln!("headroom: {e}"),
        }
        stored.renewals = view::next_renewals(store, view::today());
        stored.last_reads = match store.last_reads() {
            Ok(reads) => reads.into_iter().map(|(id, at)| (id.as_str().to_owned(), at)).collect(),
            Err(e) => {
                eprintln!("headroom: {e}");
                Vec::new()
            }
        };
        hidden = hidden_ids(store);
        notices::after_read(&c.notifier, store, &view::without_hidden(&snapshot, &hidden));
        renewals = stored.renewals.clone();
        schedules = store
            .renewals()
            .map(|rs| {
                rs.into_iter()
                    .map(|r| (r.account_id.as_str().to_owned(), r.schedule))
                    .collect()
            })
            .unwrap_or_else(|e| {
                eprintln!("headroom: {e}");
                Vec::new()
            });
    }
    // Hidden Accounts stay out of the Usage Feed as out of the popup and the tray.
    write_feed(&view::without_hidden(&snapshot, &hidden), &stored);
    for a in &snapshot.accounts {
        eprintln!(
            "headroom: {} account {}: {}",
            a.provider.name(),
            a.id,
            status_word(&a.status)
        );
    }
    // The charts look back 30 days at most (the longest range). SQL filters the samples; the
    // store lock is held for that query alone and the index is built after it is released.
    let since = UnixTime(snapshot.taken_at.0 - 31 * 86_400);
    let samples = lock(&c.store).as_ref().map(|store| store.history_since(since));
    let history = match samples {
        Some(Ok(h)) => headroom::history::index(h.iter()),
        Some(Err(e)) => {
            eprintln!("headroom: {e}");
            headroom::history::Index::new()
        }
        None => headroom::history::Index::new(),
    };
    type Times = Vec<(String, UnixTime)>;
    let (retry_at, broken_since): (Times, Times) = {
        let engine = lock(&c.engine);
        let at = |f: &dyn Fn(&str) -> Option<UnixTime>| {
            snapshot
                .accounts
                .iter()
                .filter_map(|a| f(&a.id).map(|t| (a.id.clone(), t)))
                .collect()
        };
        (at(&|id| engine.retry_at(id)), at(&|id| engine.login_broken_since(id)))
    };
    let shown = view::without_hidden(&snapshot, &hidden);
    ui_thread::update(&c.app, move |s, tx, ui| {
        // An Account added, removed or hidden can change the Pinned providers items: rebuild
        // them here (Tray::new needs the UI thread), then draw their titles.
        sync_trays(ui);
        s.title_due = set_tray_titles(&shown);
        if let Some(at) = s.title_due {
            tx.wake_after(at.saturating_duration_since(Instant::now()));
        }
        view::remember_ok(&mut s.last_ok, &snapshot);
        s.snapshot = Some(snapshot);
        s.reading = s.reading.saturating_sub(1);
        s.hidden = hidden;
        s.retry_at = retry_at;
        s.broken_since = broken_since;
        s.renewals = renewals;
        s.schedules = schedules;
        s.history = history;
    });
    settings::refresh(None);
}

/// Accounts signed in inside Headroom, from the state store.
pub(super) fn signed_in_accounts(store: &Store) -> Vec<AccountRecord> {
    match store.accounts() {
        Ok(accounts) => accounts
            .into_iter()
            .filter(|a| a.source == AccountSource::SignedIn)
            .collect(),
        Err(e) => {
            eprintln!("headroom: {e}");
            Vec::new()
        }
    }
}

pub(super) fn status_word(status: &headroom_core::AccountStatus) -> String {
    match status {
        headroom_core::AccountStatus::Ok(r) => format!(
            "ok, {} Usage Windows ({})",
            r.windows.len(),
            r.windows
                .iter()
                .map(|w| format!("{} {}%", w.id, w.percent_used.value()))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        headroom_core::AccountStatus::Failed(e) => format!("{e}"),
        headroom_core::AccountStatus::Unreadable(e) => format!("{e}"),
        headroom_core::AccountStatus::Disabled { reason } => format!("disabled: {reason}"),
    }
}
