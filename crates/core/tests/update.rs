//! In-app updates (ADR 0005): release selection against a fake GitHub release server (RecordedTransport, never
//! the real GitHub), the SHA256SUMS + minisign check, and the update lifecycle.

use headroom_core::update::{
    Blocker, Channel, Effect, Event, Install, Offer, TrustKey, UpdateError, UpdateState, Version, check, download,
    step, verify,
};
use headroom_core::{HttpResponse, RecordedTransport};
use hegel::TestCase;
use hegel::generators as gs;

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/update");
const ASSET: &str = "Headroom-0.2.0-macos-universal.zip";
const API: &str = "http://127.0.0.1:9/repos/FasalZein/headroom/releases";

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{FIX}/{name}")).unwrap_or_else(|e| panic!("read fixture {name}: {e}"))
}

fn key(name: &str) -> TrustKey {
    let text = String::from_utf8(fixture(name)).expect("pub key is text");
    TrustKey::from_config(text.lines().nth(1).expect("second line holds the key"))
}

fn release(tag: &str, pre: bool, draft: bool, assets: &[&str]) -> String {
    let assets: Vec<String> = assets
        .iter()
        .map(|n| format!(r#"{{"name":"{n}","browser_download_url":"http://127.0.0.1:9/dl/{tag}/{n}"}}"#))
        .collect();
    format!(
        r#"{{"tag_name":"{tag}","html_url":"http://127.0.0.1:9/releases/{tag}","draft":{draft},"prerelease":{pre},"assets":[{}]}}"#,
        assets.join(",")
    )
}

fn server(releases: &[String]) -> RecordedTransport {
    let list = format!("[{}]", releases.join(","));
    RecordedTransport::new()
        .respond(API, HttpResponse::json(200, list))
        .respond(
            "http://127.0.0.1:9/dl/v0.2.0/SHA256SUMS",
            HttpResponse::json(200, fixture("SHA256SUMS")),
        )
        .respond(
            "http://127.0.0.1:9/dl/v0.2.0/SHA256SUMS.minisig",
            HttpResponse::json(200, fixture("SHA256SUMS.minisig")),
        )
        .respond(
            format!("http://127.0.0.1:9/dl/v0.2.0/{ASSET}"),
            HttpResponse::json(200, fixture(ASSET)),
        )
}

const FILES: &[&str] = &[ASSET, "SHA256SUMS", "SHA256SUMS.minisig"];

fn v(s: &str) -> Version {
    Version::parse(s).expect(s)
}

// Requirement: a newer stable release is offered with its asset, checksums and signature; with a real key it is
// installable, and its download verifies.
#[test]
fn newer_release_is_offered_and_its_download_verifies() {
    let http = server(&[
        release("v0.2.0", false, false, FILES),
        release("v0.1.0", false, false, FILES),
    ]);
    let k = key("test.pub");
    let o = check(&http, API, &v("0.1.0"), Channel::Stable, None, Install::MacApp, &k)
        .unwrap()
        .expect("offer");
    assert_eq!((o.version.to_string(), o.blocker), ("0.2.0".to_owned(), None));
    let verified = download(&http, o.files.as_ref().unwrap(), &k)
        .unwrap()
        .verify(&k)
        .unwrap();
    assert_eq!((verified.name(), verified.bytes()), (ASSET, &fixture(ASSET)[..]));
}

// Requirement: stable ignores pre-releases and drafts; beta takes the newest pre-release; a skipped version is
// not offered; no newer release offers nothing.
#[test]
fn channel_draft_and_skip_rules() {
    let list = [
        release("v0.3.0-beta.1", true, false, FILES),
        release("v0.4.0", false, true, FILES),
        release("v0.2.0", false, false, FILES),
    ];
    let k = key("test.pub");
    let pick = |cur: &str, ch, skip: Option<Version>| {
        check(&server(&list), API, &v(cur), ch, skip.as_ref(), Install::MacApp, &k)
            .unwrap()
            .map(|o| o.version.to_string())
    };
    assert_eq!(pick("0.1.0", Channel::Stable, None).as_deref(), Some("0.2.0"));
    assert_eq!(pick("0.1.0", Channel::Beta, None).as_deref(), Some("0.3.0-beta.1"));
    assert_eq!(pick("0.1.0", Channel::Stable, Some(v("0.2.0"))), None);
    assert_eq!(pick("0.2.0", Channel::Stable, None), None);
}

// Requirement: the placeholder key may notify but never installs: the offer is blocked and download refuses
// before any file request.
#[test]
fn placeholder_key_notifies_but_refuses_to_install() {
    assert_eq!(
        TrustKey::embedded(),
        TrustKey::Placeholder,
        "release key is still the placeholder"
    );
    let http = server(&[release("v0.2.0", false, false, FILES)]);
    let o = check(
        &http,
        API,
        &v("0.1.0"),
        Channel::Stable,
        None,
        Install::MacApp,
        &TrustKey::Placeholder,
    )
    .unwrap()
    .expect("offer");
    assert_eq!(o.blocker, Some(Blocker::PlaceholderKey));
    assert_eq!(
        download(&http, o.files.as_ref().unwrap(), &TrustKey::Placeholder).unwrap_err(),
        UpdateError::PlaceholderKey
    );
    assert_eq!(http.requests(), vec![API.to_owned()]);
    let (s, fx) = step(&UpdateState::Available(o), Event::Install);
    assert!(matches!(s, UpdateState::Available(_)) && fx.is_empty());
}

// Requirement: a .tar.gz install is told to update by hand; a release without the signature file is not
// installable.
#[test]
fn tarball_and_unsigned_release_are_blocked() {
    let k = key("test.pub");
    let tar = check(
        &server(&[release("v0.2.0", false, false, FILES)]),
        API,
        &v("0.1.0"),
        Channel::Stable,
        None,
        Install::LinuxTarball { arch: "x64" },
        &k,
    )
    .unwrap()
    .unwrap();
    assert_eq!(tar.blocker, Some(Blocker::ManualInstall));
    let unsigned = check(
        &server(&[release("v0.2.0", false, false, &[ASSET, "SHA256SUMS"])]),
        API,
        &v("0.1.0"),
        Channel::Stable,
        None,
        Install::MacApp,
        &k,
    )
    .unwrap()
    .unwrap();
    assert_eq!(unsigned.blocker, Some(Blocker::MissingAsset));
}

// Requirement: refuse on any mismatch: a changed asset, a changed SHA256SUMS, a signature by another key, an asset
// not listed.
#[test]
fn any_mismatch_refuses() {
    let k = key("test.pub");
    let (sums, sig, asset) = (fixture("SHA256SUMS"), fixture("SHA256SUMS.minisig"), fixture(ASSET));
    assert!(verify(&k, &sums, &sig, ASSET, asset.clone()).is_ok());
    let mut changed = asset.clone();
    changed[0] ^= 1;
    assert_eq!(
        verify(&k, &sums, &sig, ASSET, changed).unwrap_err(),
        UpdateError::HashMismatch { asset: ASSET.into() }
    );
    let mut sums2 = sums.clone();
    sums2[0] = if sums2[0] == b'0' { b'1' } else { b'0' };
    assert_eq!(
        verify(&k, &sums2, &sig, ASSET, asset.clone()).unwrap_err(),
        UpdateError::BadSignature
    );
    assert_eq!(
        verify(&k, &sums, &fixture("SHA256SUMS.other.minisig"), ASSET, asset.clone()).unwrap_err(),
        UpdateError::BadSignature
    );
    assert_eq!(
        verify(&key("other.pub"), &sums, &sig, ASSET, asset.clone()).unwrap_err(),
        UpdateError::BadSignature
    );
    assert_eq!(
        verify(&k, &sums, &sig, "Headroom-0.2.0-windows-x64.msi", asset).unwrap_err(),
        UpdateError::NotListed("Headroom-0.2.0-windows-x64.msi".into())
    );
}

fn version_text(tc: &TestCase) -> String {
    let n = || gs::integers::<u64>().max_value(2);
    let mut s = format!("{}.{}.{}", tc.draw(n()), tc.draw(n()), tc.draw(n()));
    let ids = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            "alpha", "beta", "rc", "0", "1", "2", "10", "x-1",
        ]))
        .max_size(3),
    );
    if !ids.is_empty() {
        s.push('-');
        s.push_str(&ids.join("."));
    }
    s
}

// Differential: version order equals the semver crate's precedence (SemVer 2.0 §11), and Display round-trips.
#[hegel::test(test_cases = 1000)]
fn version_order_matches_semver(tc: TestCase) {
    let (a, b) = (version_text(&tc), version_text(&tc));
    let (va, vb) = (v(&a), v(&b));
    let (sa, sb) = (semver::Version::parse(&a).unwrap(), semver::Version::parse(&b).unwrap());
    assert_eq!(va.cmp(&vb), sa.cmp_precedence(&sb), "{a} vs {b}");
    assert_eq!(va.to_string(), a);
}

fn an_offer(tc: &TestCase) -> Offer {
    let blocker = tc.draw(gs::optional(gs::sampled_from(vec![
        Blocker::PlaceholderKey,
        Blocker::ManualInstall,
        Blocker::MissingAsset,
    ])));
    Offer {
        version: v("0.2.0"),
        notes_url: "n".into(),
        files: None,
        blocker,
    }
}

fn an_event(tc: &TestCase) -> Event {
    let r = |tc: &TestCase| {
        if tc.draw(gs::booleans()) {
            Ok(())
        } else {
            Err("x".to_owned())
        }
    };
    match tc.draw(gs::integers::<u8>().max_value(7)) {
        0 => Event::Check,
        1 => Event::Checked(match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => Ok(None),
            1 => Ok(Some(an_offer(tc))),
            _ => Err("x".into()),
        }),
        2 => Event::Install,
        3 => Event::Downloaded(r(tc)),
        4 => Event::Verified(r(tc)),
        5 => Event::Installed(r(tc)),
        6 => Event::Later,
        _ => Event::Skip,
    }
}

// Requirement (trust model): the install starts only right after a successful verification of an unblocked offer,
// and a download only for an unblocked offer, whatever the order of events.
#[hegel::test(test_cases = 1000)]
fn install_only_after_verification(tc: TestCase) {
    let mut s = UpdateState::Idle;
    for _ in 0..tc.draw(gs::integers::<usize>().max_value(30)) {
        let e = an_event(&tc);
        let before = s.clone();
        let (next, fx) = step(&s, e.clone());
        for f in &fx {
            match f {
                Effect::StartInstall(o) => {
                    assert!(
                        matches!(before, UpdateState::Verifying(_)) && e == Event::Verified(Ok(())),
                        "{before:?} {e:?}"
                    );
                    assert_eq!(o.blocker, None);
                }
                Effect::StartDownload(o) => assert_eq!(o.blocker, None, "{before:?}"),
                _ => {}
            }
        }
        // Busy states ignore Check, Later and Skip.
        if before.busy() && matches!(e, Event::Check | Event::Later | Event::Skip) {
            assert_eq!((&next, fx.len()), (&before, 0));
        }
        s = next;
    }
}

// Requirement: the channel and the skipped version survive a restart; a fresh store follows stable.
#[test]
fn update_prefs_survive_reopen() {
    use headroom_core::store::{Store, UpdatePrefs};
    let dir = std::env::temp_dir().join(format!("headroom-update-prefs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("state.sqlite3");
    let _ = std::fs::remove_file(&path);
    let want = UpdatePrefs {
        channel: Channel::Beta,
        skipped: Some(v("0.3.0-beta.2")),
    };
    {
        let store = Store::open(&path).expect("open");
        assert_eq!(store.update_prefs().expect("prefs"), UpdatePrefs::default());
        store.save_update_prefs(&want).expect("save");
    }
    assert_eq!(Store::open(&path).expect("reopen").update_prefs().expect("prefs"), want);
    std::fs::remove_dir_all(&dir).expect("clean up");
}
