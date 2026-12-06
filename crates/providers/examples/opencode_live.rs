//! Live check of the OpenCode Detected Account: reads OpenCode's auth.json, prints the Account
//! label (key redacted to its last 4) and the usage report. Never prints the key.
//! `cargo run -p headroom-providers --example opencode_live`

use headroom_core::{Provider, UnixTime};
use headroom_providers::{DirectTransport, OpenCodeProvider};

fn main() {
    let provider = OpenCodeProvider::new();
    let accounts = provider.detect().expect("OpenCode: detect");
    if accounts.is_empty() {
        println!(
            "no OpenCode login in {:?}",
            headroom_providers::opencode::default_auth_file()
        );
    }
    let now = UnixTime(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after 1970")
            .as_secs() as i64,
    );
    for a in accounts {
        println!("{} from {}", a.label, a.source.display());
        match provider.read_usage(&a, &DirectTransport::new(), now) {
            Ok(r) => println!("{r:#?}"),
            Err(e) => println!("read failed: {e}"),
        }
    }
}
