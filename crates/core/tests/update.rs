//! In-app updates (ADR 0005): release selection against a fake GitHub release server (RecordedTransport, never
//! the real GitHub), the SHA256SUMS + minisign check, and the update lifecycle.

use headroom_core::update::{
    Asset, Blocker, Channel, Effect, Event, Gen, Install, Offer, OfferFiles, TrustKey, UpdateError, UpdateState,
    Updater, Version, build_version, check, download, msi_version, verify,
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
    let mut u = Updater::new(Channel::Stable, None, true);
    let row = checked(&mut u, Some(o));
    assert_eq!(u.step(Event::Install(row)), Vec::new());
    assert!(matches!(u.phase(), UpdateState::Available(_)));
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
    let version = tc.draw(gs::sampled_from(vec![
        "0.2.0",
        "0.2.1",
        "0.3.0-beta.1",
        "0.3.0-beta.2",
        "0.3.0",
    ]));
    let asset = Asset {
        name: format!("Headroom-{version}-macos-universal.zip"),
        url: format!("http://127.0.0.1:9/{version}"),
    };
    Offer {
        version: v(version),
        notes_url: format!("n/{version}"),
        files: blocker.is_none().then(|| OfferFiles {
            asset,
            sums_url: "s".into(),
            signature_url: "g".into(),
        }),
        blocker,
    }
}

fn a_result(tc: &TestCase) -> Result<(), String> {
    if tc.draw(gs::booleans()) {
        Ok(())
    } else {
        Err("x".to_owned())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Download,
    Verify,
    Install,
}

/// The independent model of the lifecycle's safety rules; it never calls `Updater::step` to decide.
struct Model {
    channel: Channel,
    skipped: Option<Version>,
    /// Bumped by every accepted channel change and skip.
    epoch: u64,
    /// Checks started: (generation, epoch).
    checks: Vec<(Gen, u64)>,
    /// Operations started and not yet answered: (op, generation).
    in_flight: Vec<(Op, Gen)>,
    /// Downloads started: generation -> (offer, epoch).
    downloads: std::collections::HashMap<Gen, (Offer, u64)>,
    /// The epoch of the check that published the shown offer.
    published: Option<u64>,
    /// Generations rows were drawn for (old rows can still be pressed).
    drawn: Vec<Gen>,
}

// Requirements (ADR 0005, review P1s): no install without a verification of the same offer generation; at most one
// download/verify/install in flight; a skip or channel change never yields a stale offer or install; a skipped
// version is never offered; actions of an old row and results of another generation change nothing; and a current,
// successful verification always starts exactly one install. Random interleavings of timer checks, UI actions on
// fresh and stale rows, delayed and duplicate completions, and channel changes, checked against [`Model`].
#[hegel::test(test_cases = 2000)]
fn lifecycle_matches_model(tc: TestCase) {
    let packaged = tc.draw(gs::integers::<u8>().max_value(9)) > 0;
    let mut m = Updater::new(Channel::Stable, None, packaged);
    let mut md = Model {
        channel: Channel::Stable,
        skipped: None,
        epoch: 0,
        checks: Vec::new(),
        in_flight: Vec::new(),
        downloads: Default::default(),
        published: None,
        drawn: vec![0],
    };
    for _ in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(60)) {
        let before = m.clone();
        let g_any = |tc: &TestCase, md: &Model| -> Gen {
            if tc.draw(gs::booleans()) {
                before.generation()
            } else {
                tc.draw(gs::sampled_from(md.drawn.clone()))
            }
        };
        let mut answered: Option<(Op, Gen)> = None;
        let mut answered_check: Option<(Gen, u64)> = None;
        let e = match tc.draw(gs::integers::<u8>().max_value(8)) {
            0 => Event::Check,
            1 if !md.checks.is_empty() => {
                let i = tc.draw(gs::integers::<usize>().max_value(md.checks.len() - 1));
                let (generation, epoch) = md.checks.remove(i);
                answered_check = Some((generation, epoch));
                let result = match tc.draw(gs::integers::<u8>().max_value(3)) {
                    0 => Ok(None),
                    1 => Err("x".into()),
                    _ => Ok(Some(an_offer(&tc))),
                };
                Event::Checked { generation, result }
            }
            2 => Event::Install(g_any(&tc, &md)),
            3 => Event::Later(g_any(&tc, &md)),
            4 => Event::Skip(g_any(&tc, &md)),
            5 if !md.in_flight.is_empty() => {
                let i = tc.draw(gs::integers::<usize>().max_value(md.in_flight.len() - 1));
                let (op, generation) = md.in_flight.remove(i);
                answered = Some((op, generation));
                let result = a_result(&tc);
                match op {
                    Op::Download => Event::Downloaded { generation, result },
                    Op::Verify => Event::Verified { generation, result },
                    Op::Install => Event::Installed { generation, result },
                }
            }
            6 => Event::SetChannel(tc.draw(gs::sampled_from(vec![Channel::Stable, Channel::Beta]))),
            // A duplicate or stale completion nobody is waiting for.
            _ => {
                let generation = g_any(&tc, &md);
                let result = a_result(&tc);
                match tc.draw(gs::integers::<u8>().max_value(2)) {
                    0 => Event::Downloaded { generation, result },
                    1 => Event::Verified { generation, result },
                    _ => Event::Installed { generation, result },
                }
            }
        };
        // Phantom completions only reach the machine when no such operation runs (a real worker answers once).
        if answered.is_none()
            && matches!(
                e,
                Event::Downloaded { .. } | Event::Verified { .. } | Event::Installed { .. }
            )
            && !md.in_flight.is_empty()
        {
            continue;
        }
        let fx = m.step(e.clone());

        // Model: preference changes.
        let skip_accepted = matches!(e, Event::Skip(g) if g == before.generation())
            && matches!(
                before.phase(),
                UpdateState::Available(_) | UpdateState::Failed { offer: Some(_), .. }
            );
        if skip_accepted {
            md.skipped = before.phase().shown_offer().map(|o| o.version.clone());
            md.epoch += 1;
            assert!(
                fx.contains(&Effect::SaveSkipped(md.skipped.clone().unwrap())),
                "{e:?} {fx:?}"
            );
        }
        if let Event::SetChannel(c) = e
            && c != md.channel
        {
            md.channel = c;
            md.epoch += 1;
            assert!(fx.contains(&Effect::SaveChannel(c)), "{fx:?}");
        }
        // Old rows and other generations change nothing.
        if let Event::Install(g) | Event::Later(g) | Event::Skip(g) = e
            && g != before.generation()
        {
            assert_eq!((&m, fx.len()), (&before, 0), "stale action {e:?}");
        }
        let expect_install = matches!(e, Event::Verified { generation, result: Ok(()) } if generation == before.generation())
            && matches!(before.phase(), UpdateState::Verifying(_))
            && md
                .downloads
                .get(&before.generation())
                .is_some_and(|(_, ep)| *ep == md.epoch);
        let mut installs = 0;
        for f in &fx {
            match f {
                Effect::StartCheck {
                    generation,
                    channel,
                    skipped,
                } => {
                    assert!(packaged, "a development build never checks");
                    assert_eq!((channel, skipped), (&md.channel, &md.skipped), "check with stale prefs");
                    md.checks.push((*generation, md.epoch));
                }
                Effect::StartDownload { generation, offer } => {
                    assert_eq!(offer.blocker, None);
                    assert_eq!(
                        md.published,
                        Some(md.epoch),
                        "download of an offer from before a pref change"
                    );
                    assert!(md.in_flight.is_empty(), "second operation {:?}", md.in_flight);
                    md.in_flight.push((Op::Download, *generation));
                    md.downloads.insert(*generation, (offer.clone(), md.epoch));
                }
                Effect::StartVerify { generation } => {
                    assert_eq!(
                        answered,
                        Some((Op::Download, *generation)),
                        "verify without its download"
                    );
                    assert!(matches!(e, Event::Downloaded { result: Ok(()), .. }));
                    md.in_flight.push((Op::Verify, *generation));
                }
                Effect::StartInstall { generation } => {
                    installs += 1;
                    assert_eq!(
                        answered,
                        Some((Op::Verify, *generation)),
                        "install without verify of generation {generation}"
                    );
                    assert!(matches!(e, Event::Verified { result: Ok(()), .. }));
                    let (o, ep) = &md.downloads[generation];
                    assert_eq!((o.blocker, *ep), (None, md.epoch), "stale install");
                    md.in_flight.push((Op::Install, *generation));
                }
                Effect::SaveSkipped(_) | Effect::SaveChannel(_) => {}
            }
        }
        assert_eq!(installs, usize::from(expect_install), "{before:?} {e:?}");
        assert!(md.in_flight.len() <= 1, "{:?}", md.in_flight);
        // A shown offer is never the skipped one and comes from a check of the current preferences.
        if let UpdateState::Available(o) = m.phase() {
            if !matches!(before.phase(), UpdateState::Available(_)) {
                md.published = answered_check.map(|(_, ep)| ep);
            }
            assert_ne!(Some(&o.version), md.skipped.as_ref(), "skipped version offered");
            assert_eq!(md.published, Some(md.epoch), "offer from a check before a pref change");
        }
        if matches!(m.phase(), UpdateState::Idle | UpdateState::Checking) {
            md.published = None;
        }
        md.drawn.push(m.generation());
    }
}

fn offer_of(version: &str) -> Offer {
    Offer {
        version: v(version),
        notes_url: "n".into(),
        files: None,
        blocker: None,
    }
}

fn checked(u: &mut Updater, o: Option<Offer>) -> Gen {
    let fx = u.step(Event::Check);
    let Some(Effect::StartCheck { generation, .. }) = fx.first() else {
        panic!("no check: {fx:?}")
    };
    u.step(Event::Checked {
        generation: *generation,
        result: Ok(o),
    });
    u.generation()
}

// Review P1 (stale UI intent): a row drawn for offer A must not install offer B published before its click.
#[test]
fn old_row_cannot_act_on_a_newer_offer() {
    let mut u = Updater::new(Channel::Beta, None, true);
    let row_a = checked(&mut u, Some(offer_of("0.2.0")));
    checked(&mut u, Some(offer_of("0.3.0-beta.1")));
    assert_eq!(u.step(Event::Install(row_a)), Vec::new());
    assert_eq!(u.step(Event::Skip(row_a)), Vec::new());
    assert!(matches!(u.phase(), UpdateState::Available(o) if o.version == v("0.3.0-beta.1")));
}

// Review P1 (preference races): a check that started before Skip cannot re-offer the skipped version, and one
// that started on Beta cannot publish after the switch to Stable.
#[test]
fn skip_and_channel_change_drop_racing_checks() {
    let mut u = Updater::new(Channel::Beta, None, true);
    let row = checked(&mut u, Some(offer_of("0.3.0-beta.1")));
    u.step(Event::Skip(row));
    let fx = u.step(Event::Check);
    assert!(matches!(&fx[..], [Effect::StartCheck { skipped: Some(s), .. }] if *s == v("0.3.0-beta.1")));
    let Some(Effect::StartCheck { generation, .. }) = fx.first().cloned() else {
        unreachable!()
    };
    u.step(Event::Checked {
        generation,
        result: Ok(Some(offer_of("0.3.0-beta.1"))),
    });
    assert_eq!(u.phase(), &UpdateState::Idle);

    let fx = u.step(Event::Check);
    let Some(Effect::StartCheck {
        generation: beta_check, ..
    }) = fx.first().cloned()
    else {
        unreachable!()
    };
    u.step(Event::SetChannel(Channel::Stable));
    u.step(Event::Checked {
        generation: beta_check,
        result: Ok(Some(offer_of("0.3.0-beta.2"))),
    });
    assert_eq!(u.phase(), &UpdateState::Checking);
}

// Review P1: a channel change during a download drops it; its failure leaves no retryable obsolete offer.
#[test]
fn channel_change_during_download_rechecks() {
    let mut u = Updater::new(Channel::Beta, None, true);
    let row = checked(&mut u, Some(offer_of("0.3.0-beta.1")));
    let fx = u.step(Event::Install(row));
    let Some(Effect::StartDownload { generation, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    u.step(Event::SetChannel(Channel::Stable));
    let fx = u.step(Event::Downloaded {
        generation,
        result: Ok(()),
    });
    assert!(
        matches!(
            &fx[..],
            [Effect::StartCheck {
                channel: Channel::Stable,
                ..
            }]
        ),
        "{fx:?}"
    );
}

// Review P1 (dev binaries): a build without the packaged marker never checks, from any entry.
#[test]
fn development_build_never_checks() {
    let mut u = Updater::new(Channel::Stable, None, false);
    assert_eq!(u.step(Event::Check), Vec::new());
    assert_eq!(
        u.step(Event::SetChannel(Channel::Beta)),
        vec![Effect::SaveChannel(Channel::Beta)]
    );
    assert_eq!(u.phase(), &UpdateState::Idle);
}

// Progress: the full positive path emits exactly one install, for the verified generation.
#[test]
fn verified_offer_installs_once() {
    let mut u = Updater::new(Channel::Stable, None, true);
    let row = checked(&mut u, Some(offer_of("0.2.0")));
    let Some(Effect::StartDownload { generation, .. }) = u.step(Event::Install(row)).first().cloned() else {
        panic!()
    };
    assert_eq!(
        u.step(Event::Downloaded {
            generation,
            result: Ok(())
        }),
        vec![Effect::StartVerify { generation }]
    );
    assert_eq!(
        u.step(Event::Verified {
            generation,
            result: Ok(())
        }),
        vec![Effect::StartInstall { generation }]
    );
    assert_eq!(
        u.step(Event::Verified {
            generation,
            result: Ok(())
        }),
        Vec::new()
    );
}

fn msi_candidate(tc: &TestCase) -> String {
    let n = |m: u64| gs::integers::<u64>().max_value(m);
    let mut s = format!("{}.{}.{}", tc.draw(n(3)), tc.draw(n(3)), tc.draw(n(64)));
    if tc.draw(gs::booleans()) {
        s.push_str(&format!(
            "-{}.{}",
            tc.draw(gs::sampled_from(vec!["alpha", "beta", "rc"])),
            tc.draw(n(299))
        ));
    }
    s
}

// Review P1 (release identity): MSI versions keep SemVer order for the supported pre-releases, so a beta
// upgrades to a later beta and to its release (semver crate as the oracle), and fit Windows Installer's fields.
#[hegel::test(test_cases = 1000)]
fn msi_version_order_matches_semver(tc: TestCase) {
    let (a, b) = (msi_candidate(&tc), msi_candidate(&tc));
    let key = |s: &str| -> (u64, u64, u64) {
        let m = msi_version(&v(s)).unwrap_or_else(|| panic!("{s} has no MSI version"));
        let f: Vec<u64> = m.split('.').map(|x| x.parse().expect("number")).collect();
        assert!(f[0] <= 255 && f[1] <= 255 && f[2] <= 65535, "{m}");
        (f[0], f[1], f[2])
    };
    let (sa, sb) = (semver::Version::parse(&a).unwrap(), semver::Version::parse(&b).unwrap());
    assert_eq!(key(&a).cmp(&key(&b)), sa.cmp_precedence(&sb), "{a} vs {b}");
}

// Review P1 (release identity): the binary takes the tag's version, pre-release suffix included, and refuses a
// tag that does not belong to the crate version.
#[test]
fn build_version_follows_the_tag() {
    assert_eq!(build_version("0.3.0", Some("0.3.0-beta.2")), Ok(v("0.3.0-beta.2")));
    assert_eq!(build_version("0.3.0", None), Ok(v("0.3.0")));
    assert!(build_version("0.3.0", Some("0.3.1-beta.1")).is_err());
    assert!(build_version("0.3.0", Some("nope")).is_err());
    assert!(v("0.3.0-beta.2") < v("0.3.0-beta.10") && v("0.3.0-beta.10") < v("0.3.0"));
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
        store.save_update_channel(Channel::Beta).expect("save channel");
        store.save_skipped_version(want.skipped.as_ref()).expect("save skip");
    }
    assert_eq!(Store::open(&path).expect("reopen").update_prefs().expect("prefs"), want);
    std::fs::remove_dir_all(&dir).expect("clean up");
}

// Review P1 (cross-process lost update): two Headroom processes on one data file, A switches the channel while B
// saves a skip from an older read; neither write loses the other's field, in either order.
#[test]
fn update_prefs_writes_from_two_processes_keep_both_fields() {
    use headroom_core::store::Store;
    let dir = std::env::temp_dir().join(format!("headroom-update-prefs2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for skip_first in [false, true] {
        let path = dir.join(format!("state-{skip_first}.sqlite3"));
        let _ = std::fs::remove_file(&path);
        let (a, b) = (Store::open(&path).expect("A"), Store::open(&path).expect("B"));
        let _stale_a = a.update_prefs().expect("A reads");
        let _stale_b = b.update_prefs().expect("B reads");
        if skip_first {
            b.save_skipped_version(Some(&v("0.3.0"))).expect("B skip");
            a.save_update_channel(Channel::Beta).expect("A channel");
        } else {
            a.save_update_channel(Channel::Beta).expect("A channel");
            b.save_skipped_version(Some(&v("0.3.0"))).expect("B skip");
        }
        let p = Store::open(&path).expect("reopen").update_prefs().expect("prefs");
        assert_eq!(
            (p.channel, p.skipped),
            (Channel::Beta, Some(v("0.3.0"))),
            "skip first: {skip_first}"
        );
    }
    std::fs::remove_dir_all(&dir).expect("clean up");
}
