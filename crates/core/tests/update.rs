//! In-app updates (ADR 0005): release selection against a fake GitHub release server (RecordedTransport, never
//! the real GitHub), the SHA256SUMS + minisign check, and the update lifecycle.

use headroom_core::update::{
    Asset, Blocker, Channel, CheckOutcome, Effect, Event, Gen, Hosts, Install, Offer, OfferFiles, Source, TrustKey,
    UpdateError, UpdateState, Updater, Version, build_version, check, check_zip, download, msi_version, verify,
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
    let o = check(
        &http,
        &Source::test(API),
        &v("0.1.0"),
        Channel::Stable,
        None,
        Install::MacApp,
        &k,
    )
    .unwrap()
    .expect("offer");
    assert_eq!((o.version.to_string(), o.blocker), ("0.2.0".to_owned(), None));
    let verified = download(&http, o.files.as_ref().unwrap(), &k, Hosts::TestServer)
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
        check(
            &server(&list),
            &Source::test(API),
            &v(cur),
            ch,
            skip.as_ref(),
            Install::MacApp,
            &k,
        )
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
    let http = server(&[release("v0.2.0", false, false, FILES)]);
    let o = check(
        &http,
        &Source::test(API),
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
        download(
            &http,
            o.files.as_ref().unwrap(),
            &TrustKey::Placeholder,
            Hosts::TestServer
        )
        .unwrap_err(),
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
        &Source::test(API),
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
        &Source::test(API),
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

fn gh_release(asset_host: &str) -> String {
    let n = |f: &str| {
        format!(
            r#"{{"name":"{f}","browser_download_url":"https://{asset_host}/FasalZein/headroom/releases/download/v0.2.0/{f}"}}"#
        )
    };
    format!(
        r#"[{{"tag_name":"v0.2.0","html_url":"https://{asset_host}/notes","draft":false,"prerelease":false,"assets":[{},{},{}]}}]"#,
        n(ASSET),
        n("SHA256SUMS"),
        n("SHA256SUMS.minisig")
    )
}

const GH_API: &str = "https://api.github.com/repos/FasalZein/headroom/releases?per_page=30";

// First review P2 (URL policy): in production the release list may point only at GitHub's hosts: an asset or
// release page elsewhere is no installable asset, and a release list or download on another host, or reached by
// a redirect to one, is refused before any request there; a redirect to GitHub's download host is followed.
#[test]
fn update_requests_stay_on_github_hosts() {
    let k = key("test.pub");
    let run = |http: &RecordedTransport| {
        check(
            http,
            &Source::github(),
            &v("0.1.0"),
            Channel::Stable,
            None,
            Install::MacApp,
            &k,
        )
    };
    let evil = RecordedTransport::new().respond(GH_API, HttpResponse::json(200, gh_release("evil.example")));
    let o = run(&evil).unwrap().expect("offer");
    assert_eq!((o.files.is_none(), o.blocker), (true, Some(Blocker::MissingAsset)));
    assert_eq!(o.notes_url, "https://github.com/FasalZein/headroom/releases");
    assert!(
        check(
            &evil,
            &Source {
                releases_url: "http://api.github.com/x".into(),
                hosts: Hosts::GitHub
            },
            &v("0.1.0"),
            Channel::Stable,
            None,
            Install::MacApp,
            &k
        )
        .is_err()
    );

    let base = "https://github.com/FasalZein/headroom/releases/download/v0.2.0";
    let redirect = |to: &str| HttpResponse {
        status: 302,
        headers: vec![("location".into(), to.into())],
        body: Vec::new(),
    };
    let good = RecordedTransport::new()
        .respond(GH_API, HttpResponse::json(200, gh_release("github.com")))
        .respond(
            format!("{base}/SHA256SUMS"),
            HttpResponse {
                status: 200,
                headers: vec![],
                body: fixture("SHA256SUMS"),
            },
        )
        .respond(
            format!("{base}/SHA256SUMS.minisig"),
            HttpResponse {
                status: 200,
                headers: vec![],
                body: fixture("SHA256SUMS.minisig"),
            },
        )
        .respond(
            format!("{base}/{ASSET}"),
            redirect("https://objects.githubusercontent.com/a"),
        )
        .respond(
            "https://objects.githubusercontent.com/a",
            HttpResponse {
                status: 200,
                headers: vec![],
                body: fixture(ASSET),
            },
        );
    let o = run(&good).unwrap().expect("offer");
    assert_eq!(o.blocker, None);
    let d = download(&good, o.files.as_ref().unwrap(), &k, Hosts::GitHub).expect("download over a GitHub redirect");
    assert_eq!(d.verify(&k).expect("verifies").bytes(), &fixture(ASSET)[..]);

    let bad = RecordedTransport::new()
        .respond(format!("{base}/SHA256SUMS"), redirect("https://evil.example/sums"))
        .respond(
            "https://evil.example/sums",
            HttpResponse {
                status: 200,
                headers: vec![],
                body: fixture("SHA256SUMS"),
            },
        );
    assert!(matches!(
        download(&bad, o.files.as_ref().unwrap(), &k, Hosts::GitHub),
        Err(UpdateError::Fetch(_))
    ));
    assert!(
        !bad.requests().iter().any(|u| u.contains("evil")),
        "requested {:?}",
        bad.requests()
    );
}

/// A zip's central directory and end record (what [`check_zip`] reads), entries (name, unix mode).
fn zip_of(entries: &[(&str, u32)]) -> Vec<u8> {
    let mut cd = Vec::new();
    for (name, mode) in entries {
        let mut e = vec![0x50, 0x4b, 0x01, 0x02];
        e.resize(46, 0);
        e[28..30].copy_from_slice(&(name.len() as u16).to_le_bytes());
        e[38..42].copy_from_slice(&(mode << 16).to_le_bytes());
        e.extend_from_slice(name.as_bytes());
        cd.extend(e);
    }
    let mut end = vec![0x50, 0x4b, 0x05, 0x06];
    end.resize(22, 0);
    end[10..12].copy_from_slice(&(entries.len() as u16).to_le_bytes());
    end[12..16].copy_from_slice(&(cd.len() as u32).to_le_bytes());
    cd.extend(end);
    cd
}

// First review P2 (archive containment): an entry outside Headroom.app (absolute, "..", backslash, another top
// folder) or any symlink refuses the archive before it is unpacked; ditto's own layout passes. Independent oracle.
#[hegel::test(test_cases = 1000)]
fn macos_zip_entries_stay_inside_the_app(tc: TestCase) {
    let parts = [
        "Headroom.app",
        "Contents",
        "MacOS",
        "Headroom",
        "..",
        ".",
        "__MACOSX",
        "",
        "a\\b",
        "/etc",
    ];
    let mut entries: Vec<(String, u32)> = Vec::new();
    for _ in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(5)) {
        let ids = tc.draw(
            gs::vecs(gs::integers::<usize>().max_value(parts.len() - 1))
                .min_size(1)
                .max_size(4),
        );
        let mut name: Vec<&str> = ids.iter().map(|&i| parts[i]).collect();
        if tc.draw(gs::booleans()) {
            name.insert(0, "Headroom.app");
        }
        let mode = tc.draw(gs::sampled_from(vec![0o100644u32, 0o100755, 0o040755, 0o120777]));
        entries.push((name.join("/"), mode));
    }
    let ok = |(n, m): &(String, u32)| {
        let top = n.split('/').next() == Some("Headroom.app") || n.split('/').next() == Some("__MACOSX");
        top && n.contains('/') && !n.contains('\\') && !n.split('/').any(|c| c == "..") && m & 0o170000 != 0o120000
    };
    let want = entries.iter().all(ok);
    let refs: Vec<(&str, u32)> = entries.iter().map(|(n, m)| (n.as_str(), *m)).collect();
    assert_eq!(check_zip(&zip_of(&refs)).is_ok(), want, "{entries:?}");
}

// First review P2: a real ditto-made archive passes, and bytes that are no zip do not.
#[test]
fn ditto_layout_passes_and_garbage_fails() {
    assert!(
        check_zip(&zip_of(&[
            ("Headroom.app/", 0o040755),
            ("Headroom.app/Contents/MacOS/Headroom", 0o100755),
            ("__MACOSX/._Headroom.app", 0o100644)
        ]))
        .is_ok()
    );
    assert!(check_zip(b"not a zip").is_err());
    assert!(check_zip(&zip_of(&[])).is_err());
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

/// An independent model of ADR 0005's lifecycle, written from the ADR's rules (not from `Updater::step`): its own
/// phase, generation and preferences; it predicts the next phase and the exact effects of every event.
#[derive(Clone, Debug, PartialEq)]
enum MPhase {
    Idle,
    Checking,
    Available(Offer),
    Downloading(Offer),
    Verifying(Offer),
    Ready(Offer),
    Installing(Offer),
    Failed(Option<Offer>),
}

struct Model {
    phase: MPhase,
    generation: Gen,
    channel: Channel,
    skipped: Option<Version>,
    packaged: bool,
    /// A channel change during a download, verification or install: its result is dropped for a new check.
    dropped: bool,
}

impl Model {
    fn shown(&self) -> Option<&Offer> {
        match &self.phase {
            MPhase::Available(o)
            | MPhase::Downloading(o)
            | MPhase::Verifying(o)
            | MPhase::Ready(o)
            | MPhase::Installing(o) => Some(o),
            MPhase::Failed(o) => o.as_ref(),
            MPhase::Idle | MPhase::Checking => None,
        }
    }
    fn working(&self) -> bool {
        matches!(
            self.phase,
            MPhase::Downloading(_) | MPhase::Verifying(_) | MPhase::Ready(_) | MPhase::Installing(_)
        )
    }
    fn new_check(&mut self) -> Vec<Effect> {
        self.generation += 1;
        self.dropped = false;
        self.phase = MPhase::Checking;
        vec![Effect::StartCheck {
            generation: self.generation,
            channel: self.channel,
            skipped: self.skipped.clone(),
        }]
    }
    /// The ADR's rules, event by event.
    fn apply(&mut self, e: &Event) -> Vec<Effect> {
        let g = self.generation;
        match e {
            Event::Check => {
                if self.packaged && !self.working() && self.phase != MPhase::Checking {
                    return self.new_check();
                }
            }
            Event::Checked { generation, result } if *generation == g && self.phase == MPhase::Checking => {
                self.phase = match result {
                    Ok(Some(o)) if self.skipped.as_ref() == Some(&o.version) => MPhase::Idle,
                    Ok(Some(o)) => MPhase::Available(o.clone()),
                    Ok(None) => MPhase::Idle,
                    Err(_) => MPhase::Failed(None),
                };
            }
            Event::Install(generation) if *generation == g => {
                let retryable = matches!(self.phase, MPhase::Available(_) | MPhase::Failed(Some(_)));
                if let (true, Some(o)) = (retryable, self.shown().cloned())
                    && o.blocker.is_none()
                {
                    self.generation += 1;
                    self.phase = MPhase::Downloading(o.clone());
                    return vec![Effect::StartDownload {
                        generation: self.generation,
                        offer: o,
                    }];
                }
            }
            Event::Downloaded { generation, result } if *generation == g => {
                if let MPhase::Downloading(o) = self.phase.clone() {
                    if self.dropped {
                        return self.new_check();
                    }
                    if result.is_ok() {
                        self.phase = MPhase::Verifying(o);
                        return vec![Effect::StartVerify { generation: g }];
                    }
                    self.phase = MPhase::Failed(Some(o));
                }
            }
            Event::Verified { generation, result } if *generation == g => {
                if let MPhase::Verifying(o) = self.phase.clone() {
                    if self.dropped {
                        return self.new_check();
                    }
                    if result.is_ok() {
                        self.phase = MPhase::Ready(o);
                        return vec![Effect::StartInstall { generation: g }];
                    }
                    self.phase = MPhase::Failed(Some(o));
                }
            }
            Event::Installed { generation, result } if *generation == g => match (self.phase.clone(), result) {
                (MPhase::Ready(o), Ok(())) => self.phase = MPhase::Installing(o),
                (MPhase::Ready(o) | MPhase::Installing(o), Err(_)) => {
                    if self.dropped {
                        return self.new_check();
                    }
                    self.phase = MPhase::Failed(Some(o));
                }
                _ => {}
            },
            Event::Later(generation)
                if *generation == g && matches!(self.phase, MPhase::Available(_) | MPhase::Failed(_)) =>
            {
                self.phase = MPhase::Idle;
            }
            Event::Skip(generation)
                if *generation == g && matches!(self.phase, MPhase::Available(_) | MPhase::Failed(Some(_))) =>
            {
                let v = self.shown().map(|o| o.version.clone()).expect("an offer is shown");
                self.skipped = Some(v.clone());
                self.generation += 1;
                self.phase = MPhase::Idle;
                return vec![Effect::SaveSkipped(v)];
            }
            Event::SetChannel(c) if *c != self.channel => {
                self.channel = *c;
                let mut fx = vec![Effect::SaveChannel(*c)];
                if self.working() {
                    self.dropped = true;
                } else if self.packaged {
                    fx.extend(self.new_check());
                } else {
                    self.generation += 1;
                }
                return fx;
            }
            _ => {}
        }
        Vec::new()
    }
}

fn same_phase(m: &MPhase, s: &UpdateState) -> bool {
    match (m, s) {
        (MPhase::Idle, UpdateState::Idle) | (MPhase::Checking, UpdateState::Checking) => true,
        (MPhase::Available(a), UpdateState::Available(b))
        | (MPhase::Downloading(a), UpdateState::Downloading(b))
        | (MPhase::Verifying(a), UpdateState::Verifying(b))
        | (MPhase::Ready(a), UpdateState::Ready(b))
        | (MPhase::Installing(a), UpdateState::Installing(b)) => a == b,
        (MPhase::Failed(a), UpdateState::Failed { offer, .. }) => a == offer,
        _ => false,
    }
}

// Requirements (ADR 0005, review P1s): from any history of timer checks, UI actions on fresh and stale rows,
// delayed, duplicate and wrong-phase completions and channel changes, the machine takes exactly the phase,
// generation and effects the independent [`Model`] predicts. On top: no install without a successful
// verification of the same generation, at most one download/verify/install in flight, and a skipped version is never
// shown. Half of the events follow the happy path of the current phase, so every phase is reached.
#[hegel::test(test_cases = 2000)]
fn lifecycle_matches_model(tc: TestCase) {
    let packaged = tc.draw(gs::integers::<u8>().max_value(9)) > 0;
    let channel = tc.draw(gs::sampled_from(vec![Channel::Stable, Channel::Beta]));
    let mut m = Updater::new(channel, None, packaged);
    let mut md = Model {
        phase: MPhase::Idle,
        generation: 0,
        channel,
        skipped: None,
        packaged,
        dropped: false,
    };
    let mut seen: Vec<Gen> = vec![0];
    let mut in_flight: Option<Gen> = None;
    for _ in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(80)) {
        let g = if tc.draw(gs::integers::<u8>().max_value(3)) > 0 {
            md.generation
        } else {
            tc.draw(gs::sampled_from(seen.clone()))
        };
        let happy = tc.draw(gs::booleans());
        let e = if happy {
            match &md.phase {
                MPhase::Idle | MPhase::Failed(None) => Event::Check,
                MPhase::Checking => Event::Checked {
                    generation: g,
                    result: Ok(Some(an_offer(&tc))),
                },
                MPhase::Available(_) | MPhase::Failed(Some(_)) => Event::Install(g),
                MPhase::Downloading(_) => Event::Downloaded {
                    generation: g,
                    result: a_result(&tc),
                },
                MPhase::Verifying(_) => Event::Verified {
                    generation: g,
                    result: a_result(&tc),
                },
                MPhase::Ready(_) | MPhase::Installing(_) => Event::Installed {
                    generation: g,
                    result: a_result(&tc),
                },
            }
        } else {
            match tc.draw(gs::integers::<u8>().max_value(9)) {
                0 => Event::Check,
                1 => Event::Checked {
                    generation: g,
                    result: match tc.draw(gs::integers::<u8>().max_value(2)) {
                        0 => Ok(None),
                        1 => Err("x".into()),
                        _ => Ok(Some(an_offer(&tc))),
                    },
                },
                2 => Event::Install(g),
                3 => Event::Later(g),
                4 => Event::Skip(g),
                5 => Event::SetChannel(tc.draw(gs::sampled_from(vec![Channel::Stable, Channel::Beta]))),
                6 => Event::Downloaded {
                    generation: g,
                    result: a_result(&tc),
                },
                7 => Event::Verified {
                    generation: g,
                    result: a_result(&tc),
                },
                _ => Event::Installed {
                    generation: g,
                    result: a_result(&tc),
                },
            }
        };
        let before_phase = md.phase.clone();
        let fx = m.step(e.clone());
        let want = md.apply(&e);
        assert_eq!(fx, want, "effects of {e:?} in {before_phase:?}");
        assert!(
            same_phase(&md.phase, m.phase()),
            "{e:?}: model {:?}, machine {:?}",
            md.phase,
            m.phase()
        );
        assert_eq!(m.generation(), md.generation, "{e:?}");
        assert_eq!((m.channel(), m.skipped()), (md.channel, md.skipped.as_ref()));
        for f in &fx {
            match f {
                Effect::StartCheck { .. } => assert!(packaged, "a development build checked"),
                Effect::StartDownload { generation, offer } => {
                    assert_eq!(offer.blocker, None);
                    in_flight = Some(*generation);
                }
                Effect::StartInstall { generation } => {
                    assert!(
                        matches!(&before_phase, MPhase::Verifying(_))
                            && matches!(e, Event::Verified { result: Ok(()), generation: eg } if eg == *generation),
                        "install without a verification of generation {generation}"
                    );
                    assert_eq!(in_flight, Some(*generation), "install of another download");
                }
                _ => {}
            }
        }
        if !md.working() {
            in_flight = None;
        }
        if let UpdateState::Available(o) = m.phase() {
            assert_ne!(Some(&o.version), m.skipped(), "skipped version shown");
        }
        seen.push(m.generation());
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

// Closure review P1 (stale status): a check that started on Beta and answers after the switch to Stable must not
// set the status Settings shows; the accepted check of the new channel does.
#[test]
fn stale_check_does_not_set_the_status() {
    let mut u = Updater::new(Channel::Beta, None, true);
    let Some(Effect::StartCheck { generation: beta, .. }) = u.step(Event::Check).first().cloned() else {
        panic!()
    };
    let fx = u.step(Event::SetChannel(Channel::Stable));
    let Some(Effect::StartCheck { generation: stable, .. }) = fx.get(1).cloned() else {
        panic!("{fx:?}")
    };
    u.step(Event::Checked {
        generation: beta,
        result: Ok(Some(offer_of("0.3.0-beta.1"))),
    });
    assert_eq!(u.last_check(), None, "a stale check set the status");
    u.step(Event::Checked {
        generation: stable,
        result: Ok(None),
    });
    assert_eq!(u.last_check(), Some(&CheckOutcome::UpToDate));
    let Some(Effect::StartCheck { generation, .. }) = u.step(Event::Check).first().cloned() else {
        panic!()
    };
    u.step(Event::Checked {
        generation,
        result: Err("offline".into()),
    });
    assert_eq!(u.last_check(), Some(&CheckOutcome::Failed("offline".into())));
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

/// A version text across the MSI domain's edges: fields at 255/256 and patch at 64/65, N at 299/300, supported and
/// unsupported pre-release forms; `like` (when given) shares its core, so beta → beta → release pairs come up.
fn msi_candidate(tc: &TestCase, like: Option<(u64, u64, u64)>) -> (String, (u64, u64, u64)) {
    let field = |tc: &TestCase| tc.draw(gs::sampled_from(vec![0u64, 1, 2, 3, 254, 255, 256]));
    let core = match like {
        Some(c) if tc.draw(gs::booleans()) => c,
        _ => (field(tc), field(tc), tc.draw(gs::integers::<u64>().max_value(66))),
    };
    let mut s = format!("{}.{}.{}", core.0, core.1, core.2);
    match tc.draw(gs::integers::<u8>().max_value(4)) {
        0 | 1 => {}
        2 | 3 => {
            let tag = tc.draw(gs::sampled_from(vec!["alpha", "beta", "rc", "gamma"]));
            let n = tc.draw(gs::sampled_from(vec![0u64, 1, 2, 10, 298, 299, 300, 301]));
            s.push_str(&format!("-{tag}.{n}"));
        }
        _ => s.push_str(tc.draw(gs::sampled_from(vec!["-beta", "-beta.1.2", "-1", "-rc.x"]))),
    }
    (s, core)
}

/// The supported domain, from ADR 0005 (independent of `msi_version`).
fn msi_supported(s: &semver::Version) -> bool {
    let pre_ok = match s.pre.as_str() {
        "" => true,
        p => match p.split('.').collect::<Vec<_>>()[..] {
            [tag, n] => ["alpha", "beta", "rc"].contains(&tag) && n.parse::<u64>().is_ok_and(|n| n < 300),
            _ => false,
        },
    };
    s.major <= 255 && s.minor <= 255 && s.patch <= 64 && pre_ok
}

// Review P1 (release identity) and closure review P2: MSI versions exist exactly for the supported domain (fields
// within Windows Installer's limits, alpha/beta/rc.N with N < 300) and keep SemVer order there, so a beta upgrades
// to a later beta and to its release (semver crate as the oracle).
#[hegel::test(test_cases = 2000)]
fn msi_version_order_matches_semver(tc: TestCase) {
    let (a, core) = msi_candidate(&tc, None);
    let (b, _) = msi_candidate(&tc, Some(core));
    let (sa, sb) = (semver::Version::parse(&a).unwrap(), semver::Version::parse(&b).unwrap());
    let key = |s: &str| -> Option<(u64, u64, u64)> {
        let m = msi_version(&v(s))?;
        let f: Vec<u64> = m.split('.').map(|x| x.parse().expect("number")).collect();
        assert!(f[0] <= 255 && f[1] <= 255 && f[2] <= 65535, "{m}");
        Some((f[0], f[1], f[2]))
    };
    let (ka, kb) = (key(&a), key(&b));
    assert_eq!(ka.is_some(), msi_supported(&sa), "{a}");
    assert_eq!(kb.is_some(), msi_supported(&sb), "{b}");
    if let (Some(ka), Some(kb)) = (ka, kb) {
        assert_eq!(ka.cmp(&kb), sa.cmp_precedence(&sb), "{a} vs {b}");
    }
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
