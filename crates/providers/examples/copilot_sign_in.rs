//! Live check of the Copilot device-code sign-in: starts a code on github.com (or the GHE.com host
//! given as the first argument), prints the code and link, polls until approved, denied or expired,
//! and prints the Account it would add. Stores nothing; never prints the token.
//!
//! cargo run -p headroom-providers --example copilot_sign_in [octocorp.ghe.com]

use headroom_providers::copilot::GitHubHost;
use headroom_providers::device_code::SystemClock;
use headroom_providers::{CopilotProvider, DirectTransport};

fn main() {
    let host = GitHubHost::parse(&std::env::args().nth(1).unwrap_or_default()).unwrap_or_else(|e| panic!("{e}"));
    let result = CopilotProvider::from_env().sign_in(&host, &DirectTransport::new(), &SystemClock, &mut |code| {
        println!("enter {} at {}", code.user_code, code.link());
    });
    match result {
        Ok(signed) => println!(
            "signed in: {} ({}), token expires at {:?}",
            signed.label,
            signed.record.provider_account_id.as_deref().unwrap_or("-"),
            signed.record.expires_at.map(|t| t.0)
        ),
        Err(e) => println!("{e}"),
    }
}
