//! Live check of the Copilot Provider on this machine: detects the Copilot logins and reads each
//! one's usage once. Prints account ids, the Subscription and Usage Windows; never a token.
//!
//! cargo run -p headroom-providers --example copilot_live

use std::time::{SystemTime, UNIX_EPOCH};

use headroom_core::{AccountStatus, Provider, Snapshot, UnixTime};
use headroom_providers::{CopilotProvider, DirectTransport};

fn main() {
    let now = UnixTime(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64);
    let provider = CopilotProvider::from_env();
    let snapshot = Snapshot::read_all(&[&provider as &dyn Provider], &DirectTransport::new(), now);
    for a in &snapshot.accounts {
        println!("{} ({:?})", a.id, a.source);
        match &a.status {
            AccountStatus::Ok(r) => {
                println!("  subscription: {:?}", r.subscription);
                for w in &r.windows {
                    println!(
                        "  {} {}: {:.1}% used, resets at {:?}",
                        w.id,
                        w.label,
                        w.percent_used.value(),
                        w.resets_at.map(|t| t.0)
                    );
                }
            }
            other => println!("  {other:?}"),
        }
    }
}
