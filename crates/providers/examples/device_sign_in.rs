//! Live device-code sign-in check for Amp, Muse Code or OpenCode: shows the code and link, waits
//! for approval, then prints the Account label, its Provider account id and one usage read.
//! Stores nothing and never prints a token.
//! `cargo run -p headroom-providers --example device_sign_in -- <amp|muse|opencode>`

use headroom_core::{DetectedAccount, Provider};
use headroom_providers::device_code::{Clock, DeviceCode, SystemClock};
use headroom_providers::{AmpProvider, DirectTransport, MuseProvider, OpenCodeProvider};

fn main() {
    let which = std::env::args().nth(1).unwrap_or_default();
    let http = DirectTransport::new();
    let mut show = |code: &DeviceCode| println!("Enter {} at {}", code.user_code, code.link());
    let (amp, muse, opencode) = (AmpProvider::new(), MuseProvider::new(), OpenCodeProvider::new());
    let provider: &dyn Provider = match which.as_str() {
        "amp" => &amp,
        "muse" => &muse,
        "opencode" => &opencode,
        other => panic!("device_sign_in: unknown Provider {other:?}; use amp, muse or opencode"),
    };
    let signed = match which.as_str() {
        "amp" => amp.sign_in(&http, &SystemClock, &mut show),
        "muse" => muse.sign_in(&http, &SystemClock, &mut show),
        _ => opencode.sign_in(&http, &SystemClock, &mut show),
    }
    .unwrap_or_else(|e| panic!("{e}"));
    println!("signed in: {} ({:?})", signed.label, signed.record.provider_account_id);
    let login = DetectedAccount {
        provider: signed.provider,
        label: signed.label,
        provider_account_id: signed.record.provider_account_id,
        source: "device sign-in".into(),
        access_token: signed.record.access_token,
        expires_at: signed.record.expires_at,
    };
    match provider.read_usage(&login, &http, SystemClock.now()) {
        Ok(r) => println!("{r:#?}"),
        Err(e) => println!("read failed: {e}"),
    }
}
