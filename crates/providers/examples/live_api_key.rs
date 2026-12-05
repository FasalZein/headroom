//! Live check of an API-key Provider (ticket #10): signs in through the core API-key sign-in
//! against the real endpoint, with an in-memory secret store and a throw-away state store, and
//! prints the usage report. The key comes from HEADROOM_LIVE_KEY and is never printed; the
//! Account label is redacted (OpenRouter labels show part of the key).
//!
//!   HEADROOM_LIVE_KEY=... cargo run -p headroom-providers --example live_api_key -- <ollama|openrouter|zai>

use std::time::{SystemTime, UNIX_EPOCH};

use headroom_core::{
    ApiKeyProvider, ChunkedStore, MAX_ENTRY_BYTES, MemoryEntries, Secret, Store, UnixTime, sign_in_with_api_key,
};
use headroom_providers::{DirectTransport, OllamaProvider, OpenRouterProvider, ZaiProvider};

fn main() {
    let which = std::env::args()
        .nth(1)
        .expect("usage: live_api_key <ollama|openrouter|zai>");
    let provider: Box<dyn ApiKeyProvider> = match which.as_str() {
        "ollama" => Box::new(OllamaProvider::new()),
        "openrouter" => Box::new(OpenRouterProvider::with_env_key(None)),
        "zai" => Box::new(ZaiProvider::new()),
        other => panic!("unknown Provider {other:?}: use ollama, openrouter or zai"),
    };
    let key = Secret::new(std::env::var("HEADROOM_LIVE_KEY").expect("HEADROOM_LIVE_KEY is not set"));
    let now = UnixTime(SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_secs() as i64);
    let dir = std::env::temp_dir().join(format!("headroom-live-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let store = Store::open(&dir.join("state.sqlite3")).expect("state store");
    let secrets = ChunkedStore::new(MemoryEntries::default(), "headroom-live", MAX_ENTRY_BYTES).expect("store");
    let result = sign_in_with_api_key(provider.as_ref(), key, &DirectTransport::new(), &secrets, &store, now);
    match result {
        Ok(signed) => {
            println!(
                "signed in: provider {}, source {:?}",
                signed.account.provider.name(),
                signed.account.source
            );
            println!("label: <redacted, {} chars>", signed.account.label.chars().count());
            println!("keys stored: {}", secrets.entries().names().len());
            println!("subscription: {:?}", signed.report.subscription);
            for w in &signed.report.windows {
                println!(
                    "window {} ({}): {:.2}% used, resets {:?}, length {:?}s",
                    w.id,
                    w.label,
                    w.percent_used.value(),
                    w.resets_at.map(|t| t.0),
                    w.duration_secs
                );
            }
            for b in &signed.report.balances {
                println!(
                    "balance {} ({}): ${:.2} left of {:?}",
                    b.id, b.label, b.remaining_usd, b.limit_usd
                );
            }
        }
        Err(e) => println!("sign-in refused: {e}"),
    }
    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}
