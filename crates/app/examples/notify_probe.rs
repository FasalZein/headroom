//! Posts one notification the way the app does (same identity and crate) and reports whether the
//! OS took it: evidence that notifications post on Windows and Linux (workflow
//! notify-evidence.yml). macOS needs the bundled app instead (scripts/e2e-notify-macos.sh).
//!
//!     cargo run -p headroom --example notify_probe
//!
//! Exits 1 when the post is refused or this process cannot post.

use std::sync::mpsc;
use std::time::Duration;

use headroom::keychain::BUNDLE_ID;

fn main() {
    if let Err(e) = rune_notify::register(&rune_notify::Identity::new(BUNDLE_ID, "Headroom")) {
        eprintln!("notify_probe: register failed: {e}");
        std::process::exit(1);
    }
    let available = rune_notify::available();
    let (tx, rx) = mpsc::channel();
    rune_notify::permission(move |p| {
        let _ = tx.send(p);
    });
    let permission = rx.recv_timeout(Duration::from_secs(10));
    let n = rune_notify::Notification::new("headroom-probe", "Codex 5-hour passed 80%")
        .body("probe@example.com: 85% used")
        .info("account", "codex:probe");
    let posted = rune_notify::post(&n);
    println!(
        "notify_probe: os {} available {available} permission {permission:?} posted {posted}",
        std::env::consts::OS
    );
    // Linux posts on its own D-Bus thread: give it a moment before the process exits.
    std::thread::sleep(Duration::from_secs(2));
    if !posted {
        std::process::exit(1);
    }
}
