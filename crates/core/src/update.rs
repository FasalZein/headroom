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

/// Which hosts update requests may reach. Production: GitHub's API, its release pages and its download hosts, over
/// HTTPS only, redirects included. A test build pointed at a fake release server allows that server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hosts {
    GitHub,
    /// The explicit test release server (test-endpoints builds only).
    TestServer,
}

/// Where the release list comes from, and which hosts its files may be on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub releases_url: String,
    pub hosts: Hosts,
}

impl Source {
    /// GitHub's release list of Headroom.
    pub fn github() -> Source {
        Source {
            releases_url: RELEASES_URL.to_owned(),
            hosts: Hosts::GitHub,
        }
    }
    /// A test release server at `url` (test-endpoints builds only).
    pub fn test(url: &str) -> Source {
        Source {
            releases_url: url.to_owned(),
            hosts: Hosts::TestServer,
        }
    }
}

/// The hosts GitHub serves the release list, the release pages and the release assets from.
pub const GITHUB_HOSTS: [&str; 4] = [
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

impl Hosts {
    /// Whether `url` may be requested (or opened, for release notes).
    pub fn allows(self, url: &str) -> bool {
        match self {
            Hosts::TestServer => true,
            Hosts::GitHub => {
                let Some(rest) = url.strip_prefix("https://") else {
                    return false;
                };
                let host = rest.split(['/', '?', '#']).next().unwrap_or("");
                GITHUB_HOSTS.contains(&host)
            }
        }
    }
}

/// The largest SHA256SUMS or signature file read (they are a few lines).
pub const MAX_METADATA_BYTES: usize = 64 * 1024;

/// Checks a macOS update .zip before anything unpacks it: every entry lies inside `Headroom.app/` (or ditto's
/// `__MACOSX/` metadata), with no absolute path, no `..` component, no backslash and no symlink, and the archive
/// is a plain (not ZIP64) one whose central directory parses.
pub fn check_zip(bytes: &[u8]) -> Result<(), String> {
    let u16_at = |i: usize| -> Result<usize, String> {
        bytes
            .get(i..i + 2)
            .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
            .ok_or_else(|| "the archive is cut short".to_owned())
    };
    let u32_at = |i: usize| -> Result<usize, String> {
        bytes
            .get(i..i + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
            .ok_or_else(|| "the archive is cut short".to_owned())
    };
    let lowest = bytes.len().saturating_sub(22 + 65535);
    let eocd = (lowest..bytes.len().saturating_sub(21))
        .rev()
        .find(|&i| bytes[i..i + 4] == [0x50, 0x4b, 0x05, 0x06])
        .ok_or("not a zip archive (no end of central directory)")?;
    let (count, offset) = (u16_at(eocd + 10)?, u32_at(eocd + 16)?);
    if count == 0xffff || offset == 0xffff_ffff {
        return Err("ZIP64 archives are not accepted".to_owned());
    }
    if count == 0 {
        return Err("the archive is empty".to_owned());
    }
    let mut at = offset;
    for _ in 0..count {
        if bytes.get(at..at + 4) != Some(&[0x50, 0x4b, 0x01, 0x02][..]) {
            return Err(format!("bad central directory entry at {at}"));
        }
        let (name_len, extra, comment) = (u16_at(at + 28)?, u16_at(at + 30)?, u16_at(at + 32)?);
        let mode = (u32_at(at + 38)? >> 16) as u32;
        let raw = bytes
            .get(at + 46..at + 46 + name_len)
            .ok_or("the archive is cut short")?;
        let name = std::str::from_utf8(raw).map_err(|_| "an entry name is not UTF-8".to_owned())?;
        let inside = name.starts_with("Headroom.app/") || name.starts_with("__MACOSX/");
        if !inside || name.contains('\\') || name.split('/').any(|c| c == "..") {
            return Err(format!("entry {name:?} lies outside Headroom.app"));
        }
        if mode & 0o170000 == 0o120000 {
            return Err(format!("entry {name:?} is a symlink"));
        }
        at += 46 + name_len + extra + comment;
    }
    Ok(())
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
    let got = sha256_hex(&bytes);
    if !got.eq_ignore_ascii_case(want) {
        return Err(UpdateError::HashMismatch { asset: name.to_owned() });
    }
    Ok(Verified {
        name: name.to_owned(),
        bytes,
    })
}

/// The lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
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
pub fn offer(release: &Release, install: Install, key: &TrustKey, hosts: Hosts) -> Offer {
    // An asset on a host the updater may not reach is no asset.
    let find = |n: &str| release.assets.iter().find(|a| a.name == n && hosts.allows(&a.url));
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
        notes_url: if hosts.allows(&release.notes_url) {
            release.notes_url.clone()
        } else {
            "https://github.com/FasalZein/headroom/releases".to_owned()
        },
        files,
        blocker,
    }
}

/// GETs `url`, following up to 5 redirects by hand (the transport must not follow them): every URL, the first and
/// each redirect target, must be one `hosts` allows.
fn get(http: &dyn HttpTransport, url: &str, agent: &str, hosts: Hosts) -> Result<Vec<u8>, UpdateError> {
    let mut url = url.to_owned();
    for _ in 0..=5 {
        if !hosts.allows(&url) {
            return Err(UpdateError::Fetch(format!("{url} is not a GitHub release address")));
        }
        let req = HttpRequest::get(&url)
            .header("User-Agent", agent)
            .header("Accept", "application/vnd.github+json, */*");
        let resp = http.send(&req).map_err(|e| UpdateError::Fetch(e.to_string()))?;
        if matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
            let loc = resp
                .headers
                .iter()
                .find(|(k, _)| k == "location")
                .map(|(_, v)| v.clone())
                .ok_or_else(|| UpdateError::Fetch(format!("{url} redirected without a Location")))?;
            url = if loc.starts_with('/') {
                let origin_end = url.find("://").map_or(0, |i| i + 3);
                let host_end = url[origin_end..].find('/').map_or(url.len(), |i| origin_end + i);
                format!("{}{loc}", &url[..host_end])
            } else {
                loc
            };
            continue;
        }
        if !(200..300).contains(&resp.status) {
            return Err(UpdateError::Fetch(format!("{url} answered HTTP {}", resp.status)));
        }
        return Ok(resp.body);
    }
    Err(UpdateError::Fetch(format!("too many redirects for {url}")))
}

fn get_metadata(http: &dyn HttpTransport, url: &str, hosts: Hosts) -> Result<Vec<u8>, UpdateError> {
    let body = get(http, url, "Headroom-updater", hosts)?;
    if body.len() > MAX_METADATA_BYTES {
        return Err(UpdateError::Fetch(format!(
            "{url} is larger than {MAX_METADATA_BYTES} bytes"
        )));
    }
    Ok(body)
}

/// One check: the release list at `releases_url`, then the offer for this install, if any.
pub fn check(
    http: &dyn HttpTransport,
    source: &Source,
    current: &Version,
    channel: Channel,
    skipped: Option<&Version>,
    install: Install,
    key: &TrustKey,
) -> Result<Option<Offer>, UpdateError> {
    let (releases_url, hosts) = (source.releases_url.as_str(), source.hosts);
    // The User-Agent names the running version (the e2e release server reads it after a relaunch).
    let releases = parse_releases(&get(http, releases_url, &format!("Headroom-updater/{current}"), hosts)?)?;
    Ok(newest(&releases, current, channel, skipped).map(|r| offer(r, install, key, hosts)))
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
pub fn download(
    http: &dyn HttpTransport,
    files: &OfferFiles,
    key: &TrustKey,
    hosts: Hosts,
) -> Result<Downloaded, UpdateError> {
    if matches!(key, TrustKey::Placeholder) {
        return Err(UpdateError::PlaceholderKey);
    }
    Ok(Downloaded {
        sums: get_metadata(http, &files.sums_url, hosts)?,
        signature: get_metadata(http, &files.signature_url, hosts)?,
        name: files.asset.name.clone(),
        bytes: get(http, &files.asset.url, "Headroom-updater", hosts)?,
    })
}

/// A generation. Every check ticket, published offer and started install gets a fresh one; UI actions and worker
/// results carry the generation they belong to, and [`Updater::step`] drops any that is not current.
pub type Gen = u64;

/// The phase of the update lifecycle.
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

/// What happened. Results and UI actions name the generation they belong to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Launch, the timer, or Check now.
    Check,
    Checked {
        generation: Gen,
        result: Result<Option<Offer>, String>,
    },
    /// The user pressed Install on the row drawn for `Gen`.
    Install(Gen),
    Downloaded {
        generation: Gen,
        result: Result<(), String>,
    },
    Verified {
        generation: Gen,
        result: Result<(), String>,
    },
    /// The install step started (Ok: the app relaunches) or failed.
    Installed {
        generation: Gen,
        result: Result<(), String>,
    },
    /// Later on the row drawn for `Gen`: hide it until the next check.
    Later(Gen),
    /// Skip this version on the row drawn for `Gen`.
    Skip(Gen),
    /// Settings → General chose a channel.
    SetChannel(Channel),
}

/// What the app must do next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Check with these preferences (the machine's, never a fresh store read) and answer `Checked { generation }`.
    StartCheck {
        generation: Gen,
        channel: Channel,
        skipped: Option<Version>,
    },
    StartDownload {
        generation: Gen,
        offer: Offer,
    },
    /// Verify the download of `generation`.
    StartVerify {
        generation: Gen,
    },
    /// Install the bytes verified for `generation`.
    StartInstall {
        generation: Gen,
    },
    SaveSkipped(Version),
    SaveChannel(Channel),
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
        matches!(self, UpdateState::Checking) || self.in_flight()
    }
    /// A download, verification or install runs.
    fn in_flight(&self) -> bool {
        matches!(
            self,
            UpdateState::Downloading(_)
                | UpdateState::Verifying(_)
                | UpdateState::Ready(_)
                | UpdateState::Installing(_)
        )
    }
}

/// The outcome of the last accepted check, for Settings' status line. Only the transition that accepts a check
/// result writes it, so a stale check never shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckOutcome {
    Available(Version),
    /// No newer release on the channel, or only the skipped one.
    UpToDate,
    Failed(String),
}

/// The update lifecycle of one process: the phase, the current generation and the preferences it checks with.
/// [`Updater::step`] is the one transition function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Updater {
    phase: UpdateState,
    generation: Gen,
    channel: Channel,
    skipped: Option<Version>,
    /// A packaged build (release marker set at build time); a development binary never checks.
    packaged: bool,
    /// The channel changed while a download, verification or install was in flight: its result is dropped and a
    /// new check starts instead of a verify or install.
    stale: bool,
    last_check: Option<CheckOutcome>,
}

impl Updater {
    pub fn new(channel: Channel, skipped: Option<Version>, packaged: bool) -> Updater {
        Updater {
            phase: UpdateState::Idle,
            generation: 0,
            channel,
            skipped,
            packaged,
            stale: false,
            last_check: None,
        }
    }
    /// The outcome of the last accepted check.
    pub fn last_check(&self) -> Option<&CheckOutcome> {
        self.last_check.as_ref()
    }
    pub fn phase(&self) -> &UpdateState {
        &self.phase
    }
    /// The generation a row drawn now binds its actions to.
    pub fn generation(&self) -> Gen {
        self.generation
    }
    pub fn channel(&self) -> Channel {
        self.channel
    }
    pub fn skipped(&self) -> Option<&Version> {
        self.skipped.as_ref()
    }

    fn check(&mut self) -> Vec<Effect> {
        self.generation += 1;
        self.stale = false;
        self.phase = UpdateState::Checking;
        vec![Effect::StartCheck {
            generation: self.generation,
            channel: self.channel,
            skipped: self.skipped.clone(),
        }]
    }

    /// Applies `event`; returns the effects to run. Events that do not apply (another generation, a busy phase)
    /// change nothing.
    pub fn step(&mut self, event: Event) -> Vec<Effect> {
        use UpdateState as S;
        let cur = self.generation;
        let fail = |reason: String, o: &Offer| S::Failed {
            reason,
            offer: Some(o.clone()),
        };
        match (&self.phase, event) {
            (s, Event::Check) if self.packaged && !s.busy() => self.check(),
            (S::Checking, Event::Checked { generation, result }) if generation == cur => {
                let (phase, outcome) = match result {
                    Ok(Some(o)) if Some(&o.version) != self.skipped.as_ref() => {
                        let v = o.version.clone();
                        (S::Available(o), CheckOutcome::Available(v))
                    }
                    Ok(_) => (S::Idle, CheckOutcome::UpToDate),
                    Err(reason) => (
                        S::Failed {
                            reason: reason.clone(),
                            offer: None,
                        },
                        CheckOutcome::Failed(reason),
                    ),
                };
                self.phase = phase;
                self.last_check = Some(outcome);
                Vec::new()
            }
            (S::Available(o) | S::Failed { offer: Some(o), .. }, Event::Install(generation))
                if generation == cur && o.blocker.is_none() =>
            {
                let offer = o.clone();
                self.generation += 1;
                self.phase = S::Downloading(offer.clone());
                vec![Effect::StartDownload {
                    generation: self.generation,
                    offer,
                }]
            }
            (S::Downloading(_), Event::Downloaded { generation, .. })
            | (S::Verifying(_), Event::Verified { generation, .. })
                if generation == cur && self.stale =>
            {
                self.check()
            }
            (S::Downloading(o), Event::Downloaded { generation, result }) if generation == cur => match result {
                Ok(()) => {
                    self.phase = S::Verifying(o.clone());
                    vec![Effect::StartVerify { generation }]
                }
                Err(r) => {
                    self.phase = fail(r, o);
                    Vec::new()
                }
            },
            (S::Verifying(o), Event::Verified { generation, result }) if generation == cur => match result {
                Ok(()) => {
                    self.phase = S::Ready(o.clone());
                    vec![Effect::StartInstall { generation }]
                }
                Err(r) => {
                    self.phase = fail(r, o);
                    Vec::new()
                }
            },
            (
                S::Ready(o),
                Event::Installed {
                    generation,
                    result: Ok(()),
                },
            ) if generation == cur => {
                self.phase = S::Installing(o.clone());
                Vec::new()
            }
            (
                S::Ready(o) | S::Installing(o),
                Event::Installed {
                    generation,
                    result: Err(r),
                },
            ) if generation == cur => {
                if self.stale {
                    return self.check();
                }
                self.phase = fail(r, o);
                Vec::new()
            }
            (S::Available(_) | S::Failed { .. }, Event::Later(generation)) if generation == cur => {
                self.phase = S::Idle;
                Vec::new()
            }
            (S::Available(o) | S::Failed { offer: Some(o), .. }, Event::Skip(generation)) if generation == cur => {
                let v = o.version.clone();
                self.skipped = Some(v.clone());
                self.generation += 1;
                self.phase = S::Idle;
                vec![Effect::SaveSkipped(v)]
            }
            (s, Event::SetChannel(c)) if c != self.channel => {
                self.channel = c;
                let mut fx = vec![Effect::SaveChannel(c)];
                if s.in_flight() {
                    self.stale = true;
                } else if self.packaged {
                    fx.extend(self.check());
                } else {
                    self.generation += 1;
                }
                fx
            }
            _ => Vec::new(),
        }
    }
}

/// The MSI ProductVersion for a release version. Windows Installer compares only major.minor.build (each field
/// at most 255.255.65535), so a pre-release must sort below its release and above the previous one: build =
/// patch * 1000 + stage, where alpha.N is N, beta.N is 300 + N, rc.N is 600 + N (N < 300) and a release is 999.
/// Other pre-release forms have no MSI version.
pub fn msi_version(v: &Version) -> Option<String> {
    if v.major > 255 || v.minor > 255 || v.patch > 64 {
        return None;
    }
    let stage = match v.pre.as_slice() {
        [] => 999,
        [tag, n] if numeric(n) => {
            let n: u64 = n.parse().ok().filter(|n| *n < 300)?;
            match tag.as_str() {
                "alpha" => n,
                "beta" => 300 + n,
                "rc" => 600 + n,
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(format!("{}.{}.{}", v.major, v.minor, v.patch * 1000 + stage))
}

/// This binary's version: the release version the build was given (`HEADROOM_RELEASE_VERSION`, from the tag,
/// pre-release suffix included) or else the crate version. A release version must be the crate version or that
/// version with a pre-release suffix.
pub fn build_version(crate_version: &str, release: Option<&str>) -> Result<Version, String> {
    let krate =
        Version::parse(crate_version).ok_or_else(|| format!("crate version {crate_version:?} is not a version"))?;
    let Some(r) = release else { return Ok(krate) };
    let v = Version::parse(r).ok_or_else(|| format!("HEADROOM_RELEASE_VERSION {r:?} is not a version"))?;
    if (v.major, v.minor, v.patch) != (krate.major, krate.minor, krate.patch) || krate.is_prerelease() && v != krate {
        return Err(format!(
            "HEADROOM_RELEASE_VERSION {r} does not match the crate version {crate_version}"
        ));
    }
    Ok(v)
}
