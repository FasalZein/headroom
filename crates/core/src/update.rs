//! In-app updates (ADR 0005): pick a newer GitHub Release, download its asset for this platform, and trust it
//! only when SHA256SUMS carries a valid minisign (ed25519) signature from the key embedded in the app and the
//! asset's SHA-256 matches its line. The update lifecycle is [`UpdateState`] with [`step`] its one transition
//! function; the app runs the [`Effect`]s on worker threads and feeds their results back as [`Event`]s.

use std::cmp::Ordering;
use std::fmt;

use minisign_verify::{PublicKey, Signature};
use sha2::{Digest, Sha256};

use crate::{HttpRequest, HttpTransport};

/// The release public key (minisign format, the base64 line of the .pub file).
/// PLACEHOLDER: no release key exists yet. While this value is in use the updater may notify but refuses to
/// install (owner step: generate the key pair, put the public key here, add the secret key as the GitHub secret
/// HEADROOM_UPDATE_SIGNING_KEY; docs/adr/0005-update-trust-model.md).
pub const RELEASE_PUBLIC_KEY: &str = "PLACEHOLDER-NO-RELEASE-KEY";

/// GitHub's release list for the Headroom repository.
pub const RELEASES_URL: &str = "https://api.github.com/repos/FasalZein/headroom/releases?per_page=30";

/// Seconds between background checks.
pub const CHECK_EVERY_SECS: u64 = 6 * 3600;

/// A release version: major.minor.patch with an optional pre-release part (SemVer 2.0 precedence; build
/// metadata is not accepted).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// Dot-separated pre-release identifiers, empty for a release.
    pre: Vec<String>,
}

fn numeric(id: &str) -> bool {
    id.bytes().all(|b| b.is_ascii_digit())
}

impl Version {
    /// Parses "1.2.3" or "1.2.3-beta.1", with an optional leading "v".
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.strip_prefix('v').unwrap_or(s);
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (s, None),
        };
        let mut parts = core.split('.');
        let mut num = || -> Option<u64> {
            let p = parts.next()?;
            if p.is_empty() || !numeric(p) || (p.len() > 1 && p.starts_with('0')) {
                return None;
            }
            p.parse().ok()
        };
        let (major, minor, patch) = (num()?, num()?, num()?);
        if parts.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(p) => {
                let ids: Vec<String> = p.split('.').map(str::to_owned).collect();
                let valid = |id: &String| {
                    !id.is_empty()
                        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                        && !(id.len() > 1 && id.starts_with('0') && numeric(id))
                        && (!numeric(id) || id.parse::<u64>().is_ok())
                };
                if !ids.iter().all(valid) {
                    return None;
                }
                ids
            }
        };
        Some(Version {
            major,
            minor,
            patch,
            pre,
        })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        Ok(())
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(&other.pre) {
                        let o = match (numeric(a), numeric(b)) {
                            (true, true) => a.parse::<u64>().ok().cmp(&b.parse::<u64>().ok()),
                            (true, false) => Ordering::Less,
                            (false, true) => Ordering::Greater,
                            (false, false) => a.cmp(b),
                        };
                        if o != Ordering::Equal {
                            return o;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Which releases the user follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    /// Releases only.
    Stable,
    /// Releases and pre-releases.
    Beta,
}

impl Channel {
    pub fn key(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Beta => "beta",
        }
    }
    pub fn from_key(k: &str) -> Option<Channel> {
        match k {
            "stable" => Some(Channel::Stable),
            "beta" => Some(Channel::Beta),
            _ => None,
        }
    }
}

/// How this copy of Headroom was installed: decides the asset and whether it can replace itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Install {
    /// Headroom.app (the .zip asset).
    MacApp,
    /// The per-user .msi.
    WindowsMsi,
    /// An AppImage file (APPIMAGE set by its runtime); `arch` is x64 or arm64.
    LinuxAppImage { arch: &'static str },
    /// The .tar.gz: Headroom cannot replace itself, the user updates by hand.
    LinuxTarball { arch: &'static str },
}

impl Install {
    /// The release asset this install updates from.
    pub fn asset_name(self, v: &Version) -> String {
        match self {
            Install::MacApp => format!("Headroom-{v}-macos-universal.zip"),
            Install::WindowsMsi => format!("Headroom-{v}-windows-x64.msi"),
            Install::LinuxAppImage { arch } => format!("Headroom-{v}-linux-{arch}.AppImage"),
            Install::LinuxTarball { arch } => format!("Headroom-{v}-linux-{arch}.tar.gz"),
        }
    }
}

/// One downloadable file of a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
}

/// A published, non-draft GitHub Release with a version tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// The release page (notes).
    pub notes_url: String,
    pub prerelease: bool,
    pub assets: Vec<Asset>,
}

/// Why an offered update cannot be installed from inside the app (it is still shown).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocker {
    /// The embedded key is the placeholder: nothing can be verified.
    PlaceholderKey,
    /// A .tar.gz install: update by hand.
    ManualInstall,
    /// The release has no asset for this platform, or no SHA256SUMS / SHA256SUMS.minisig.
    MissingAsset,
}

impl Blocker {
    pub fn note(self) -> &'static str {
        match self {
            Blocker::PlaceholderKey => "This build has no release key yet: download it from the release page.",
            Blocker::ManualInstall => "Installed from the .tar.gz: download it from the release page.",
            Blocker::MissingAsset => "No signed download for this system: see the release page.",
        }
    }
}

/// An update found for this install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub version: Version,
    pub notes_url: String,
    /// The asset, SHA256SUMS and its signature, when all three exist.
    pub files: Option<OfferFiles>,
    pub blocker: Option<Blocker>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferFiles {
    pub asset: Asset,
    pub sums_url: String,
    pub signature_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    /// The release list or a file could not be fetched (no answer or a non-2xx status).
    Fetch(String),
    /// The release list is not the GitHub JSON this code reads.
    BadReleaseList(String),
    /// The embedded key is the placeholder.
    PlaceholderKey,
    /// The embedded key or the signature file does not decode.
    BadSignatureFile(String),
    /// SHA256SUMS is not signed by the embedded key.
    BadSignature,
    /// SHA256SUMS has no line for the asset.
    NotListed(String),
    /// The asset's SHA-256 differs from its SHA256SUMS line.
    HashMismatch { asset: String },
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpdateError::Fetch(e) => write!(f, "update download failed: {e}"),
            UpdateError::BadReleaseList(e) => write!(f, "the release list did not parse: {e}"),
            UpdateError::PlaceholderKey => write!(f, "this build has no release key; refusing to install"),
            UpdateError::BadSignatureFile(e) => write!(f, "the release signature did not decode: {e}"),
            UpdateError::BadSignature => write!(f, "SHA256SUMS is not signed by the Headroom release key"),
            UpdateError::NotListed(a) => write!(f, "SHA256SUMS has no line for {a}"),
            UpdateError::HashMismatch { asset } => write!(f, "{asset} does not match its SHA256SUMS line"),
        }
    }
}

impl std::error::Error for UpdateError {}

/// The trust anchor: the embedded release key, or the placeholder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrustKey {
    Placeholder,
    Key(String),
}

impl TrustKey {
    /// The key compiled into this build.
    pub fn embedded() -> TrustKey {
        TrustKey::from_config(RELEASE_PUBLIC_KEY)
    }
    pub fn from_config(s: &str) -> TrustKey {
        if s.starts_with("PLACEHOLDER") {
            TrustKey::Placeholder
        } else {
            TrustKey::Key(s.trim().to_owned())
        }
    }
}

/// Proof that an asset's bytes passed [`verify`]. Only [`verify`] makes one.
#[derive(Debug)]
pub struct Verified {
    name: String,
    bytes: Vec<u8>,
}

impl Verified {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Checks the signature over SHA256SUMS with `key`, then the asset's SHA-256 against its line. Any mismatch
/// refuses.
pub fn verify(
    key: &TrustKey,
    sums: &[u8],
    signature: &[u8],
    name: &str,
    bytes: Vec<u8>,
) -> Result<Verified, UpdateError> {
    let key = match key {
        TrustKey::Placeholder => return Err(UpdateError::PlaceholderKey),
        TrustKey::Key(k) => {
            PublicKey::from_base64(k).map_err(|e| UpdateError::BadSignatureFile(format!("public key: {e}")))?
        }
    };
    let sig_text = std::str::from_utf8(signature).map_err(|_| UpdateError::BadSignatureFile("not UTF-8".into()))?;
    let sig = Signature::decode(sig_text).map_err(|e| UpdateError::BadSignatureFile(e.to_string()))?;
    key.verify(sums, &sig, false).map_err(|_| UpdateError::BadSignature)?;
    let sums = std::str::from_utf8(sums).map_err(|_| UpdateError::BadSignature)?;
    let want = sums_line(sums, name).ok_or_else(|| UpdateError::NotListed(name.to_owned()))?;
    let got: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if !got.eq_ignore_ascii_case(want) {
        return Err(UpdateError::HashMismatch { asset: name.to_owned() });
    }
    Ok(Verified {
        name: name.to_owned(),
        bytes,
    })
}

/// The hex digest on the SHA256SUMS line for `name` ("<hex>  <name>" or "<hex> *<name>").
fn sums_line<'a>(sums: &'a str, name: &str) -> Option<&'a str> {
    sums.lines().find_map(|l| {
        let (hex, file) = l.split_once(' ')?;
        let file = file.trim_start_matches(' ').trim_start_matches('*');
        (file == name && hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hex)
    })
}

/// Reads a GitHub "list releases" answer. Drafts and tags that are not versions are left out.
pub fn parse_releases(body: &[u8]) -> Result<Vec<Release>, UpdateError> {
    let v: serde_json::Value = serde_json::from_slice(body).map_err(|e| UpdateError::BadReleaseList(e.to_string()))?;
    let list = v
        .as_array()
        .ok_or_else(|| UpdateError::BadReleaseList("not an array".into()))?;
    let mut out = Vec::new();
    for r in list {
        let str_of = |k: &str| r.get(k).and_then(|x| x.as_str());
        let tag = str_of("tag_name").ok_or_else(|| UpdateError::BadReleaseList("a release has no tag_name".into()))?;
        if r.get("draft").and_then(|d| d.as_bool()).unwrap_or(false) {
            continue;
        }
        let Some(version) = Version::parse(tag) else { continue };
        let prerelease = r.get("prerelease").and_then(|d| d.as_bool()).unwrap_or(false);
        let notes_url = str_of("html_url")
            .ok_or_else(|| UpdateError::BadReleaseList(format!("{tag}: no html_url")))?
            .to_owned();
        let mut assets = Vec::new();
        for a in r
            .get("assets")
            .and_then(|a| a.as_array())
            .map(Vec::as_slice)
            .unwrap_or(&[])
        {
            let (Some(name), Some(url)) = (
                a.get("name").and_then(|x| x.as_str()),
                a.get("browser_download_url").and_then(|x| x.as_str()),
            ) else {
                return Err(UpdateError::BadReleaseList(format!(
                    "{tag}: an asset has no name or URL"
                )));
            };
            assets.push(Asset {
                name: name.to_owned(),
                url: url.to_owned(),
            });
        }
        out.push(Release {
            version,
            notes_url,
            prerelease,
            assets,
        });
    }
    Ok(out)
}

/// The newest release newer than `current` on `channel`, unless it is the skipped version.
pub fn newest<'a>(
    releases: &'a [Release],
    current: &Version,
    channel: Channel,
    skipped: Option<&Version>,
) -> Option<&'a Release> {
    let best = releases
        .iter()
        .filter(|r| channel == Channel::Beta || !(r.prerelease || r.version.is_prerelease()))
        .filter(|r| r.version > *current)
        .max_by(|a, b| a.version.cmp(&b.version))?;
    (Some(&best.version) != skipped).then_some(best)
}

/// The offer for `release` on this install.
pub fn offer(release: &Release, install: Install, key: &TrustKey) -> Offer {
    let find = |n: &str| release.assets.iter().find(|a| a.name == n);
    let files = match (
        find(&install.asset_name(&release.version)),
        find("SHA256SUMS"),
        find("SHA256SUMS.minisig"),
    ) {
        (Some(asset), Some(sums), Some(sig)) => Some(OfferFiles {
            asset: asset.clone(),
            sums_url: sums.url.clone(),
            signature_url: sig.url.clone(),
        }),
        _ => None,
    };
    let blocker = if matches!(install, Install::LinuxTarball { .. }) {
        Some(Blocker::ManualInstall)
    } else if files.is_none() {
        Some(Blocker::MissingAsset)
    } else if matches!(key, TrustKey::Placeholder) {
        Some(Blocker::PlaceholderKey)
    } else {
        None
    };
    Offer {
        version: release.version.clone(),
        notes_url: release.notes_url.clone(),
        files,
        blocker,
    }
}

fn get(http: &dyn HttpTransport, url: &str) -> Result<Vec<u8>, UpdateError> {
    let req = HttpRequest::get(url)
        .header("User-Agent", "Headroom-updater")
        .header("Accept", "application/vnd.github+json, */*");
    let resp = http.send(&req).map_err(|e| UpdateError::Fetch(e.to_string()))?;
    if !(200..300).contains(&resp.status) {
        return Err(UpdateError::Fetch(format!("{url} answered HTTP {}", resp.status)));
    }
    Ok(resp.body)
}

/// One check: the release list at `releases_url`, then the offer for this install, if any.
pub fn check(
    http: &dyn HttpTransport,
    releases_url: &str,
    current: &Version,
    channel: Channel,
    skipped: Option<&Version>,
    install: Install,
    key: &TrustKey,
) -> Result<Option<Offer>, UpdateError> {
    let releases = parse_releases(&get(http, releases_url)?)?;
    Ok(newest(&releases, current, channel, skipped).map(|r| offer(r, install, key)))
}

/// Downloaded but not yet verified files of an offer.
#[derive(Debug)]
pub struct Downloaded {
    sums: Vec<u8>,
    signature: Vec<u8>,
    name: String,
    bytes: Vec<u8>,
}

impl Downloaded {
    /// Verifies the download against `key` ([`verify`]).
    pub fn verify(self, key: &TrustKey) -> Result<Verified, UpdateError> {
        verify(key, &self.sums, &self.signature, &self.name, self.bytes)
    }
}

/// Downloads the offer's SHA256SUMS, its signature and the asset. Refuses at once with the placeholder key.
pub fn download(http: &dyn HttpTransport, files: &OfferFiles, key: &TrustKey) -> Result<Downloaded, UpdateError> {
    if matches!(key, TrustKey::Placeholder) {
        return Err(UpdateError::PlaceholderKey);
    }
    Ok(Downloaded {
        sums: get(http, &files.sums_url)?,
        signature: get(http, &files.signature_url)?,
        name: files.asset.name.clone(),
        bytes: get(http, &files.asset.url)?,
    })
}

/// The update lifecycle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
    Available(Offer),
    Downloading(Offer),
    Verifying(Offer),
    /// Downloaded and verified; the install runs next.
    Ready(Offer),
    Installing(Offer),
    /// The last check, download, verification or install failed; `offer` is kept so Install can be retried.
    Failed {
        reason: String,
        offer: Option<Offer>,
    },
}

/// What happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Launch, the timer, or Check now.
    Check,
    Checked(Result<Option<Offer>, String>),
    /// The user pressed Install.
    Install,
    Downloaded(Result<(), String>),
    Verified(Result<(), String>),
    /// The install step started (Ok: the app relaunches) or failed.
    Installed(Result<(), String>),
    /// The user pressed Later: hide the row until the next check.
    Later,
    /// The user pressed Skip this version.
    Skip,
}

/// What the app must do next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    StartCheck,
    StartDownload(Offer),
    StartVerify(Offer),
    StartInstall(Offer),
    SaveSkipped(Version),
}

impl UpdateState {
    /// The offer the UI shows a row for.
    pub fn shown_offer(&self) -> Option<&Offer> {
        match self {
            UpdateState::Available(o)
            | UpdateState::Downloading(o)
            | UpdateState::Verifying(o)
            | UpdateState::Ready(o)
            | UpdateState::Installing(o) => Some(o),
            UpdateState::Failed { offer, .. } => offer.as_ref(),
            UpdateState::Idle | UpdateState::Checking => None,
        }
    }
    /// True while work runs: a Check, Later or Skip is ignored then.
    pub fn busy(&self) -> bool {
        matches!(
            self,
            UpdateState::Checking
                | UpdateState::Downloading(_)
                | UpdateState::Verifying(_)
                | UpdateState::Ready(_)
                | UpdateState::Installing(_)
        )
    }
}

/// The one transition function. Events that do not apply to the state change nothing.
pub fn step(state: &UpdateState, event: Event) -> (UpdateState, Vec<Effect>) {
    use UpdateState as S;
    match (state, event) {
        (s, Event::Check) if !s.busy() => (S::Checking, vec![Effect::StartCheck]),
        (S::Checking, Event::Checked(Ok(Some(o)))) => (S::Available(o), Vec::new()),
        (S::Checking, Event::Checked(Ok(None))) => (S::Idle, Vec::new()),
        (S::Checking, Event::Checked(Err(reason))) => (S::Failed { reason, offer: None }, Vec::new()),
        (S::Available(o) | S::Failed { offer: Some(o), .. }, Event::Install) if o.blocker.is_none() => {
            (S::Downloading(o.clone()), vec![Effect::StartDownload(o.clone())])
        }
        (S::Downloading(o), Event::Downloaded(Ok(()))) => {
            (S::Verifying(o.clone()), vec![Effect::StartVerify(o.clone())])
        }
        (S::Verifying(o), Event::Verified(Ok(()))) => (S::Ready(o.clone()), vec![Effect::StartInstall(o.clone())]),
        (S::Ready(o), Event::Installed(Ok(()))) => (S::Installing(o.clone()), Vec::new()),
        (S::Downloading(o), Event::Downloaded(Err(reason)))
        | (S::Verifying(o), Event::Verified(Err(reason)))
        | (S::Ready(o) | S::Installing(o), Event::Installed(Err(reason))) => (
            S::Failed {
                reason,
                offer: Some(o.clone()),
            },
            Vec::new(),
        ),
        (S::Available(_) | S::Failed { .. }, Event::Later) => (S::Idle, Vec::new()),
        (S::Available(o) | S::Failed { offer: Some(o), .. }, Event::Skip) => {
            (S::Idle, vec![Effect::SaveSkipped(o.version.clone())])
        }
        _ => (state.clone(), Vec::new()),
    }
}
