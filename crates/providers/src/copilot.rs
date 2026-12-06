//! GitHub Copilot: Detected Accounts from the Copilot editor plugins' apps.json (older hosts.json)
//! and the GitHub CLI (hosts.yml, its `gh:<host>` keychain item); device-code sign-in on github.com
//! or a GHE.com host; usage from `api.<host>/copilot_internal/user`.

use std::fmt;
use std::path::{Path, PathBuf};

use base64::Engine;
use headroom_core::{
    DetectedAccount, DetectionError, HttpRequest, HttpTransport, Percent, Provider, ProviderError, ProviderId, Secret,
    SignInMethod, TokenRecord, UnixTime, UsageReport, UsageWindow,
};
use serde_json::Value;

use crate::device_code::{self, Clock, DeviceClient, DeviceCode, DeviceFlowError};

const P: ProviderId = ProviderId::Copilot;
const USAGE_PATH: &str = "/copilot_internal/user";
/// The Copilot editor plugins' public GitHub App client id, as OpenUsage uses it (README: ToS risk).
const CLIENT_ID: &str = "Iv1.b507a08c87ecfe98";
/// The scope Copilot's own sign-in asks for; it reads `/copilot_internal/user`.
const SCOPE: &str = "read:user";

/// Where a Copilot seat lives: github.com or a GitHub Enterprise Cloud host `<name>.ghe.com`.
/// Self-hosted GitHub Enterprise Server is not supported.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum GitHubHost {
    GitHub,
    /// A `<name>.ghe.com` host, lower case.
    Enterprise(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostError(pub String);

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "\"{}\" is not github.com or a GHE.com host (enter an address like octocorp.ghe.com)",
            self.0
        )
    }
}

impl std::error::Error for HostError {}

impl GitHubHost {
    /// Reads a typed or pasted address: trims, lower-cases, drops a scheme and path. Blank or
    /// github.com is github.com; a bare name is `<name>.ghe.com`.
    pub fn parse(input: &str) -> Result<Self, HostError> {
        let mut host = input.trim().to_ascii_lowercase();
        if let Some(i) = host.find("://") {
            host = host[i + 3..].to_owned();
        }
        let host: String = host.chars().take_while(|c| !"/?#".contains(*c)).collect();
        if host.is_empty() || host == "github.com" || host == "www.github.com" {
            return Ok(GitHubHost::GitHub);
        }
        let host = if host.contains('.') {
            host
        } else {
            format!("{host}.ghe.com")
        };
        let name = host
            .strip_suffix(".ghe.com")
            .ok_or_else(|| HostError(input.to_owned()))?;
        let valid = !name.is_empty()
            && !name.starts_with('-')
            && !name.ends_with('-')
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !valid {
            return Err(HostError(input.to_owned()));
        }
        Ok(GitHubHost::Enterprise(host))
    }

    pub fn name(&self) -> &str {
        match self {
            GitHubHost::GitHub => "github.com",
            GitHubHost::Enterprise(h) => h,
        }
    }

    /// GitHub's API lives on `api.` of the same host.
    pub fn api_url(&self, path: &str) -> String {
        format!("https://api.{}{path}", self.name())
    }

    pub fn web_url(&self, path: &str) -> String {
        format!("https://{}{path}", self.name())
    }
}

/// The Provider account id of a Copilot Account: `<host>/<login>`. The usage read takes its host
/// from it, so the same login on two hosts is two Accounts.
pub fn account_id(host: &GitHubHost, login: &str) -> String {
    format!("{}/{login}", host.name())
}

/// The host of an account id made by [`account_id`].
pub fn host_of(account_id: &str) -> Result<GitHubHost, HostError> {
    let (host, login) = account_id
        .split_once('/')
        .filter(|(h, l)| !h.is_empty() && !l.is_empty())
        .ok_or_else(|| HostError(account_id.to_owned()))?;
    let _ = login;
    let parsed = GitHubHost::parse(host)?;
    if parsed.name() != host {
        return Err(HostError(account_id.to_owned()));
    }
    Ok(parsed)
}

/// Reads the GitHub CLI's keychain items (service `gh:<host>`, account = login). Read only.
pub trait GhKeyring: Send + Sync {
    /// The stored value, None when there is no such item.
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, String>;
}

/// macOS: the login keychain through `/usr/bin/security` (the tool gh's keyring library writes
/// with). Other OSes: no items (gh's Secret Service and Credential Manager items are not read yet).
pub struct SystemGhKeyring;

impl GhKeyring for SystemGhKeyring {
    #[cfg(target_os = "macos")]
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, String> {
        let out = std::process::Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", service, "-a", account, "-w"])
            .output()
            .map_err(|e| format!("cannot run /usr/bin/security: {e}"))?;
        match out.status.code() {
            Some(0) => Ok(Some(
                String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_owned(),
            )),
            // 44: errSecItemNotFound.
            Some(44) => Ok(None),
            code => Err(format!(
                "security find-generic-password -s {service} -a {account} exited with {code:?}"
            )),
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn get(&self, _service: &str, _account: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
}

pub struct CopilotProvider {
    /// The Copilot plugins' config directory (`~/.config/github-copilot`).
    copilot_dir: Option<PathBuf>,
    /// The GitHub CLI's config directory (`$GH_CONFIG_DIR` or `~/.config/gh`).
    gh_dir: Option<PathBuf>,
    keyring: Box<dyn GhKeyring>,
}

impl CopilotProvider {
    pub fn from_env() -> Self {
        let home = std::env::home_dir();
        let xdg = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join(".config")));
        let gh_dir = std::env::var_os("GH_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| xdg.as_ref().map(|x| x.join("gh")));
        Self {
            copilot_dir: xdg.map(|x| x.join("github-copilot")),
            gh_dir,
            keyring: Box::new(SystemGhKeyring),
        }
    }

    /// Reads logins from the given directories and keyring (tests).
    pub fn with_sources(
        copilot_dir: impl Into<PathBuf>,
        gh_dir: impl Into<PathBuf>,
        keyring: Box<dyn GhKeyring>,
    ) -> Self {
        Self {
            copilot_dir: Some(copilot_dir.into()),
            gh_dir: Some(gh_dir.into()),
            keyring,
        }
    }

    fn detect_copilot_files(&self, found: &mut Vec<DetectedAccount>) -> Result<(), DetectionError> {
        let Some(dir) = &self.copilot_dir else { return Ok(()) };
        for name in ["apps.json", "hosts.json"] {
            let path = dir.join(name);
            if let Some(bytes) = read_optional(&path)? {
                for account in parse_copilot_logins(&path, &bytes)? {
                    push_new(found, account);
                }
            }
        }
        Ok(())
    }

    fn detect_gh(&self, found: &mut Vec<DetectedAccount>) -> Result<(), DetectionError> {
        let Some(dir) = &self.gh_dir else { return Ok(()) };
        let path = dir.join("hosts.yml");
        let Some(bytes) = read_optional(&path)? else {
            return Ok(());
        };
        let text = String::from_utf8(bytes).map_err(|_| detection_error(&path, "not UTF-8"))?;
        for entry in parse_gh_hosts(&text) {
            let Ok(host) = GitHubHost::parse(&entry.host) else {
                continue;
            };
            if host.name() != entry.host {
                continue; // a GitHub Enterprise Server host: not supported
            }
            let Some(user) = entry.user else { continue };
            let token = match entry.oauth_token {
                Some(t) => t,
                None => {
                    let service = format!("gh:{}", entry.host);
                    let stored = match self.keyring.get(&service, &user) {
                        Ok(Some(v)) => Ok(Some(v)),
                        Ok(None) => self.keyring.get(&service, ""),
                        Err(e) => Err(e),
                    };
                    let keychain = PathBuf::from(format!("keychain:{service}"));
                    match stored.map_err(|e| detection_error(&keychain, e))? {
                        None => continue,
                        Some(v) => decode_keyring_value(&v).map_err(|e| detection_error(&keychain, e))?,
                    }
                }
            };
            push_new(
                found,
                DetectedAccount {
                    provider: P,
                    label: label(&host, &user),
                    provider_account_id: Some(account_id(&host, &user)),
                    source: path.clone(),
                    access_token: Secret::new(token),
                    expires_at: None,
                },
            );
        }
        Ok(())
    }

    /// Runs a device-code sign-in on `host`: `show` gets the code and link, then the flow polls until
    /// the user approves (Ok), the code expires or the user denies (Err). The record goes to the
    /// keychain SecretStore under the Account's key.
    pub fn sign_in(
        &self,
        host: &GitHubHost,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        show: &mut dyn FnMut(&DeviceCode),
    ) -> Result<SignedIn, SignInError> {
        let client = DeviceClient {
            start_url: host.web_url("/login/device/code"),
            token_url: host.web_url("/login/oauth/access_token"),
            client_id: CLIENT_ID.into(),
            scope: Some(SCOPE.into()),
            start_fields: Vec::new(),
            headers: vec![("User-Agent".into(), "headroom".into())],
        };
        let token = device_code::sign_in(http, clock, &client, show).map_err(SignInError::Device)?;
        let url = host.api_url("/user");
        let request = HttpRequest::get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "headroom")
            .bearer(token.access_token.clone());
        let response = http.send(&request).map_err(|e| SignInError::Profile {
            url: url.clone(),
            reason: e.reason,
        })?;
        if !(200..=299).contains(&response.status) {
            return Err(SignInError::Profile {
                url,
                reason: format!("HTTP {}", response.status),
            });
        }
        let login = serde_json::from_slice::<Value>(&response.body)
            .ok()
            .and_then(|v| v.get("login").and_then(Value::as_str).map(str::to_owned))
            .ok_or_else(|| SignInError::Profile {
                url: url.clone(),
                reason: "login is missing or not text".into(),
            })?;
        let now = clock.now();
        let id = account_id(host, &login);
        Ok(SignedIn {
            label: label(host, &login),
            record: TokenRecord {
                access_token: token.access_token,
                refresh_token: token.refresh_token,
                expires_at: token.expires_in.map(|s| UnixTime(now.0.saturating_add(s as i64))),
                provider_account_id: Some(id),
            },
        })
    }
}

/// An Account signed in inside Headroom: its label and the token record for the keychain.
#[derive(Clone, Debug)]
pub struct SignedIn {
    pub label: String,
    /// `provider_account_id` is always set (`<host>/<login>`).
    pub record: TokenRecord,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInError {
    Device(DeviceFlowError),
    /// The signed-in user's profile could not be read.
    Profile {
        url: String,
        reason: String,
    },
}

impl fmt::Display for SignInError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignInError::Device(e) => write!(f, "{}: device sign-in: {e}", P.name()),
            SignInError::Profile { url, reason } => write!(f, "{}: GET {url} failed: {reason}", P.name()),
        }
    }
}

impl std::error::Error for SignInError {}

fn label(host: &GitHubHost, login: &str) -> String {
    match host {
        GitHubHost::GitHub => login.to_owned(),
        GitHubHost::Enterprise(h) => format!("{login} ({h})"),
    }
}

/// Keeps the first login per Account id (apps.json before hosts.json before gh).
fn push_new(found: &mut Vec<DetectedAccount>, account: DetectedAccount) {
    let key = |a: &DetectedAccount| a.provider_account_id.as_deref().map(str::to_ascii_lowercase);
    if !found.iter().any(|a| key(a) == key(&account)) {
        found.push(account);
    }
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, DetectionError> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(detection_error(path, e.to_string())),
    }
}

fn detection_error(source: &Path, reason: impl Into<String>) -> DetectionError {
    DetectionError {
        provider: P,
        source: source.to_owned(),
        reason: reason.into(),
    }
}

/// gh's keyring library stores `go-keyring-base64:<base64>` or the plain token.
fn decode_keyring_value(v: &str) -> Result<String, String> {
    match v.strip_prefix("go-keyring-base64:") {
        None => Ok(v.to_owned()),
        Some(b64) => base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .ok_or_else(|| "keychain value is not valid go-keyring base64".into()),
    }
}

/// Parses the Copilot plugins' apps.json / hosts.json: an object keyed `<host>` or
/// `<host>:<client id>`, each value holding `oauth_token` and `user`.
pub fn parse_copilot_logins(source: &Path, bytes: &[u8]) -> Result<Vec<DetectedAccount>, DetectionError> {
    let doc: Value = serde_json::from_slice(bytes).map_err(|e| detection_error(source, format!("not JSON: {e}")))?;
    let entries = doc
        .as_object()
        .ok_or_else(|| detection_error(source, "not a JSON object"))?;
    let mut out = Vec::new();
    for (key, entry) in entries {
        let host_part = key.split(':').next().unwrap_or(key);
        let host = GitHubHost::parse(host_part).map_err(|e| detection_error(source, format!("key \"{key}\": {e}")))?;
        let token = entry
            .get("oauth_token")
            .and_then(Value::as_str)
            .ok_or_else(|| detection_error(source, format!("\"{key}\".oauth_token is missing or not text")))?;
        let user = entry
            .get("user")
            .and_then(Value::as_str)
            .ok_or_else(|| detection_error(source, format!("\"{key}\".user is missing or not text")))?;
        out.push(DetectedAccount {
            provider: P,
            label: label(&host, user),
            provider_account_id: Some(account_id(&host, user)),
            source: source.to_owned(),
            access_token: Secret::new(token),
            expires_at: None,
        });
    }
    Ok(out)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GhHost {
    pub host: String,
    /// The active user.
    pub user: Option<String>,
    /// Set when gh keeps the token in the file instead of the keychain.
    pub oauth_token: Option<String>,
}

/// Reads the parts of gh's hosts.yml that matter: each top-level host with its `user` and
/// `oauth_token` (the per-user `users:` map is skipped: gh's active user is `user`).
pub fn parse_gh_hosts(text: &str) -> Vec<GhHost> {
    let mut hosts: Vec<GhHost> = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        let Some((key, value)) = line.trim().split_once(':') else {
            continue;
        };
        let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
        if indent == 0 {
            hosts.push(GhHost {
                host: key.trim_matches(|c| c == '"' || c == '\'').to_owned(),
                ..Default::default()
            });
            continue;
        }
        let Some(host) = hosts.last_mut() else { continue };
        // Host-level keys share the first indent below the host; deeper ones belong to `users:`.
        if indent > 4 || value.is_empty() {
            continue;
        }
        match key {
            "user" => host.user = Some(value.to_owned()),
            "oauth_token" => host.oauth_token = Some(value.to_owned()),
            _ => {}
        }
    }
    hosts
}

/// Parses `quota_reset_date_utc` (`2027-01-01T00:00:00.000Z`) or `quota_reset_date` (`2027-01-01`).
fn parse_reset(raw: &str) -> Option<UnixTime> {
    let raw = raw.trim();
    let (date, time) = match raw.split_once('T') {
        Some((d, t)) => (d, Some(t)),
        None => (raw, None),
    };
    let mut parts = date.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let mut secs = days_from_civil(y, m, d) * 86_400;
    if let Some(t) = time {
        let t = t.strip_suffix('Z')?;
        let t = t.split('.').next()?;
        let mut hms = t.split(':');
        let h: i64 = hms.next()?.parse().ok()?;
        let mi: i64 = hms.next()?.parse().ok()?;
        let s: i64 = hms.next().unwrap_or("0").parse().ok()?;
        secs += h * 3600 + mi * 60 + s;
    }
    Some(UnixTime(secs))
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn title_case(raw: &str) -> String {
    raw.split(['_', ' ', '-'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

const SNAPSHOTS: [(&str, &str, &str); 3] = [
    ("premium_interactions", "copilot:credits", "Credits"),
    ("chat", "copilot:chat", "Chat"),
    ("completions", "copilot:completions", "Completions"),
];

/// Maps a copilot_internal/user body to a usage report. `url` names the request in errors.
/// Each metered quota (credits, chat, completions) is a monthly Usage Window; unlimited quotas and
/// quotas with no entitlement are not windows. Free plans report `limited_user_quotas` instead.
pub fn map_usage(body: &[u8], url: &str) -> Result<UsageReport, ProviderError> {
    let bad = |reason: String| ProviderError::UnexpectedResponse {
        provider: P,
        url: url.into(),
        reason,
    };
    let doc: Value = serde_json::from_slice(body).map_err(|e| bad(format!("body is not JSON: {e}")))?;
    if !doc.is_object() {
        return Err(bad(format!("body is not a JSON object: {doc}")));
    }
    let subscription = doc
        .get("copilot_plan")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(title_case);
    let reset_field = ["quota_reset_date_utc", "quota_reset_date", "limited_user_reset_date"]
        .into_iter()
        .find_map(|k| {
            doc.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(|s| (k, s))
        });
    let resets_at = match reset_field {
        None => None,
        Some((k, s)) => Some(parse_reset(s).ok_or_else(|| bad(format!("{k} is not a date: {s}")))?),
    };
    let num = |v: Option<&Value>| v.and_then(Value::as_f64);
    let mut windows = Vec::new();
    match doc.get("quota_snapshots").filter(|v| !v.is_null()) {
        Some(snaps) => {
            let snaps = snaps
                .as_object()
                .ok_or_else(|| bad(format!("quota_snapshots is not an object: {snaps}")))?;
            for (key, id, label) in SNAPSHOTS {
                let Some(s) = snaps.get(key).filter(|v| !v.is_null()) else {
                    continue;
                };
                if !s.is_object() {
                    return Err(bad(format!("quota_snapshots.{key} is not an object: {s}")));
                }
                let entitlement = num(s.get("entitlement"));
                let remaining = num(s.get("remaining"));
                let unlimited = s.get("unlimited").and_then(Value::as_bool) == Some(true)
                    || entitlement == Some(-1.0)
                    || remaining == Some(-1.0);
                if unlimited || entitlement == Some(0.0) {
                    continue;
                }
                let used = match (num(s.get("percent_remaining")), entitlement, remaining) {
                    (Some(pr), _, _) => 100.0 - pr,
                    (None, Some(e), Some(r)) if e > 0.0 => 100.0 - r / e * 100.0,
                    _ => {
                        return Err(bad(format!(
                            "quota_snapshots.{key} has neither percent_remaining nor entitlement and remaining"
                        )));
                    }
                };
                let percent_used = Percent::clamped(used).map_err(|e| bad(format!("quota_snapshots.{key}: {e}")))?;
                windows.push(UsageWindow {
                    id: id.into(),
                    label: label.into(),
                    percent_used,
                    resets_at,
                    duration_secs: None,
                });
            }
        }
        None => {
            let limited = doc.get("limited_user_quotas").filter(|v| !v.is_null());
            let monthly = doc.get("monthly_quotas").filter(|v| !v.is_null());
            if limited.is_none() && doc.get("token_based_billing").and_then(Value::as_bool) != Some(true) {
                return Err(bad("neither quota_snapshots nor limited_user_quotas is present".into()));
            }
            for (key, id, label) in &SNAPSHOTS[1..] {
                let total = num(monthly.and_then(|m| m.get(*key)));
                let left = num(limited.and_then(|m| m.get(*key)));
                let (Some(total), Some(left)) = (total, left) else {
                    continue;
                };
                if total <= 0.0 {
                    continue;
                }
                let percent_used = Percent::clamped((total - left).max(0.0) / total * 100.0)
                    .map_err(|e| bad(format!("limited_user_quotas.{key}: {e}")))?;
                windows.push(UsageWindow {
                    id: (*id).into(),
                    label: (*label).into(),
                    percent_used,
                    resets_at,
                    duration_secs: None,
                });
            }
        }
    }
    Ok(UsageReport {
        subscription,
        windows,
        balances: Vec::new(),
        reset_credits: None,
    })
}

impl Provider for CopilotProvider {
    fn id(&self) -> ProviderId {
        P
    }

    fn sign_in_methods(&self) -> &'static [SignInMethod] {
        &[SignInMethod::DeviceCode]
    }

    fn detect(&self) -> Result<Vec<DetectedAccount>, DetectionError> {
        let mut found = Vec::new();
        self.detect_copilot_files(&mut found)?;
        self.detect_gh(&mut found)?;
        Ok(found)
    }

    fn read_usage(
        &self,
        account: &DetectedAccount,
        http: &dyn HttpTransport,
        now: UnixTime,
    ) -> Result<UsageReport, ProviderError> {
        read_usage(account, http, now)
    }
}

/// Reads one Copilot Account's usage on the host its account id names. Used for Detected Accounts
/// and for Accounts signed in inside Headroom.
pub fn read_usage(
    account: &DetectedAccount,
    http: &dyn HttpTransport,
    now: UnixTime,
) -> Result<UsageReport, ProviderError> {
    if let Some(exp) = account.expires_at
        && exp <= now
    {
        return Err(ProviderError::LoginBroken {
            provider: P,
            reason: format!(
                "the access token from {} expired at {}; sign in again",
                account.source.display(),
                exp.0
            ),
        });
    }
    let id = account.provider_account_id.as_deref().unwrap_or_default();
    let host = host_of(id).map_err(|e| ProviderError::LoginBroken {
        provider: P,
        reason: format!("account id {id:?}: {e}"),
    })?;
    let url = host.api_url(USAGE_PATH);
    let request = HttpRequest::get(&url)
        .header("Accept", "application/json")
        .header("User-Agent", "headroom")
        .header("X-GitHub-Api-Version", "2025-04-01")
        .bearer(account.access_token.clone());
    let response = http.send(&request).map_err(|e| ProviderError::Network {
        provider: P,
        url: url.clone(),
        reason: e.reason,
    })?;
    match response.status {
        200..=299 => map_usage(&response.body, &url),
        401 | 403 => Err(ProviderError::LoginBroken {
            provider: P,
            reason: format!(
                "GET {url} answered HTTP {}; sign in again in {}",
                response.status,
                P.local_tool()
            ),
        }),
        429 => Err(ProviderError::BackingOff {
            provider: P,
            retry_after_secs: response.header("retry-after").and_then(|v| v.trim().parse().ok()),
        }),
        status => Err(ProviderError::UnexpectedResponse {
            provider: P,
            url,
            reason: format!("HTTP {status}"),
        }),
    }
}
