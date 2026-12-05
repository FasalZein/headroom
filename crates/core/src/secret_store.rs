//! The secret-store interface (spec, "Secrets"): one secret per Account, kept in a store of named
//! entries. The app backs it with the OS keychain through `rune::credentials`; tests use
//! [`MemoryEntries`].
//!
//! Windows Credential Manager keeps at most 2,560 bytes per entry, so [`ChunkedStore`] splits a
//! larger secret over several entries and joins them on read, transparently to callers. The same
//! limit applies on every OS so the split path behaves alike everywhere.
//!
//! Entry layout for Account key `K` under prefix `P`: the first entry is named `P/K` and holds
//! the header `HR1:<n>:<length>:<sha256>:` followed by the first piece; entries `P/K#1` …
//! `P/K#<n-1>` hold the other pieces. `<n>` is the piece count, `<length>` the secret's length in
//! bytes (both decimal) and `<sha256>` the SHA-256 of the whole secret in 64 lower-case hex digits.
//! A write stores the extra pieces first and the first entry last. A write or delete that stops
//! part way can leave pieces of two different secrets; the length and hash make such a read
//! [`SecretStoreError::Corrupt`], never a wrong secret. The exact bytes are pinned by
//! crates/core/tests/secret_store_format.rs.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use sha2::{Digest, Sha256};

use crate::{AccountId, Secret};

/// The most bytes Windows Credential Manager keeps in one entry (CRED_MAX_CREDENTIAL_BLOB_SIZE).
pub const MAX_ENTRY_BYTES: usize = 2560;

/// The smallest entry size [`ChunkedStore`] accepts: room for the longest header (two 20-digit
/// numbers and the 64-digit hash, 111 bytes) and some payload.
pub const MIN_ENTRY_BYTES: usize = 128;

const HEADER_TAG: &str = "HR1:";
const MAX_KEY_LEN: usize = 200;

/// The key an Account's secret is stored under: 1–200 ASCII letters, digits or `. _ - @ : +`.
/// The characters `/` and `#` are excluded because entry names use them.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AccountKey(String);

/// Why a string is not an [`AccountKey`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountKeyError {
    Empty,
    TooLong { len: usize },
    BadChar { ch: char },
}

impl fmt::Display for AccountKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("account key is empty"),
            Self::TooLong { len } => write!(f, "account key has {len} characters, more than {MAX_KEY_LEN}"),
            Self::BadChar { ch } => write!(f, "account key holds the character {ch:?}"),
        }
    }
}
impl std::error::Error for AccountKeyError {}

impl AccountKey {
    pub fn new(key: impl Into<String>) -> Result<Self, AccountKeyError> {
        let key = key.into();
        if key.is_empty() {
            return Err(AccountKeyError::Empty);
        }
        if key.len() > MAX_KEY_LEN {
            return Err(AccountKeyError::TooLong { len: key.len() });
        }
        if let Some(ch) = key
            .chars()
            .find(|c| !(c.is_ascii_alphanumeric() || "._-@:+".contains(*c)))
        {
            return Err(AccountKeyError::BadChar { ch });
        }
        Ok(Self(key))
    }

    /// The key of an Account's secret: its [`AccountId`] with every byte outside the key alphabet,
    /// and `+` itself, written as `+XX` (two upper-case hex digits). Distinct ids give distinct keys.
    pub fn for_account(id: &AccountId) -> Result<Self, AccountKeyError> {
        let mut key = String::with_capacity(id.as_str().len());
        for b in id.as_str().bytes() {
            if b.is_ascii_alphanumeric() || b"._-@:".contains(&b) {
                key.push(char::from(b));
            } else {
                key.push_str(&format!("+{b:02X}"));
            }
        }
        Self::new(key)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AccountKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Why a secret-store call failed. No variant carries a secret value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretStoreError {
    /// The person declined a prompt, or the store stayed locked.
    Denied { entry: String },
    /// This platform has no store.
    Unsupported,
    /// The store refused or failed; `message` comes from the backend.
    Backend {
        op: &'static str,
        entry: String,
        message: String,
    },
    /// An entry holds bytes this layout did not write.
    Corrupt { entry: String, reason: &'static str },
}

impl fmt::Display for SecretStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Denied { entry } => write!(f, "access to keychain entry {entry} was denied"),
            Self::Unsupported => f.write_str("this platform has no keychain"),
            Self::Backend { op, entry, message } => write!(f, "keychain {op} of {entry} failed: {message}"),
            Self::Corrupt { entry, reason } => write!(f, "keychain entry {entry} is corrupt: {reason}"),
        }
    }
}
impl std::error::Error for SecretStoreError {}

/// Write, read and delete one secret per Account.
pub trait SecretStore {
    /// Stores `secret` for `account`, replacing what it held.
    fn write(&self, account: &AccountKey, secret: &Secret) -> Result<(), SecretStoreError>;
    /// The secret stored for `account`, or `None`.
    fn read(&self, account: &AccountKey) -> Result<Option<Secret>, SecretStoreError>;
    /// Removes every entry of `account`; nothing stored is not an error.
    fn delete(&self, account: &AccountKey) -> Result<(), SecretStoreError>;
}

/// A store of named byte entries, each at most the size the backend allows.
pub trait EntryStore {
    /// Stores `bytes` under `name`; `label` is a human-readable account name the OS tool shows.
    fn write_entry(&self, name: &str, label: &str, bytes: &[u8]) -> Result<(), SecretStoreError>;
    fn read_entry(&self, name: &str) -> Result<Option<Vec<u8>>, SecretStoreError>;
    /// Removes `name`; nothing stored is not an error.
    fn delete_entry(&self, name: &str) -> Result<(), SecretStoreError>;
}

/// An in-memory [`EntryStore`] for tests. Clones share their entries.
#[derive(Clone, Default)]
pub struct MemoryEntries {
    entries: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    max_entry_bytes: Option<usize>,
}

impl MemoryEntries {
    /// A store that refuses entries over `max_entry_bytes`, as Credential Manager does.
    pub fn with_limit(max_entry_bytes: usize) -> Self {
        Self {
            entries: Arc::default(),
            max_entry_bytes: Some(max_entry_bytes),
        }
    }

    /// The names of every stored entry.
    pub fn names(&self) -> Vec<String> {
        self.lock().keys().cloned().collect()
    }

    /// The size in bytes of every stored entry.
    pub fn sizes(&self) -> Vec<usize> {
        self.lock().values().map(Vec::len).collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Vec<u8>>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl fmt::Debug for MemoryEntries {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryEntries").field("names", &self.names()).finish()
    }
}

impl EntryStore for MemoryEntries {
    fn write_entry(&self, name: &str, _label: &str, bytes: &[u8]) -> Result<(), SecretStoreError> {
        if self.max_entry_bytes.is_some_and(|max| bytes.len() > max) {
            return Err(SecretStoreError::Backend {
                op: "write",
                entry: name.to_owned(),
                message: format!("{} bytes exceed the entry limit", bytes.len()),
            });
        }
        self.lock().insert(name.to_owned(), bytes.to_vec());
        Ok(())
    }

    fn read_entry(&self, name: &str) -> Result<Option<Vec<u8>>, SecretStoreError> {
        Ok(self.lock().get(name).cloned())
    }

    fn delete_entry(&self, name: &str) -> Result<(), SecretStoreError> {
        self.lock().remove(name);
        Ok(())
    }
}

/// Why a [`ChunkedStore`] could not be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChunkedStoreError {
    EmptyPrefix,
    BadPrefix { ch: char },
    EntryTooSmall { max_entry_bytes: usize },
}

impl fmt::Display for ChunkedStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyPrefix => f.write_str("secret store prefix is empty"),
            Self::BadPrefix { ch } => write!(f, "secret store prefix holds the character {ch:?}"),
            Self::EntryTooSmall { max_entry_bytes } => {
                write!(f, "entry size {max_entry_bytes} is below the minimum {MIN_ENTRY_BYTES}")
            }
        }
    }
}
impl std::error::Error for ChunkedStoreError {}

/// A [`SecretStore`] over an [`EntryStore`] that splits each secret into entries of at most
/// `max_entry_bytes`.
#[derive(Clone, Debug)]
pub struct ChunkedStore<E> {
    entries: E,
    prefix: String,
    max_entry_bytes: usize,
}

impl<E: EntryStore> ChunkedStore<E> {
    /// `prefix` is the service name entries are named under (the bundle identifier in the app).
    pub fn new(entries: E, prefix: impl Into<String>, max_entry_bytes: usize) -> Result<Self, ChunkedStoreError> {
        let prefix = prefix.into();
        if prefix.is_empty() {
            return Err(ChunkedStoreError::EmptyPrefix);
        }
        if let Some(ch) = prefix.chars().find(|c| matches!(c, '/' | '#' | '\0')) {
            return Err(ChunkedStoreError::BadPrefix { ch });
        }
        if max_entry_bytes < MIN_ENTRY_BYTES {
            return Err(ChunkedStoreError::EntryTooSmall { max_entry_bytes });
        }
        Ok(Self {
            entries,
            prefix,
            max_entry_bytes,
        })
    }

    pub fn entries(&self) -> &E {
        &self.entries
    }

    /// The name of piece `index` of `account`'s secret: `prefix/key` for the first piece,
    /// `prefix/key#index` for the others.
    pub fn entry_name(&self, account: &AccountKey, index: usize) -> String {
        if index == 0 {
            format!("{}/{}", self.prefix, account.as_str())
        } else {
            format!("{}/{}#{index}", self.prefix, account.as_str())
        }
    }
}

impl<E: EntryStore> SecretStore for ChunkedStore<E> {
    fn write(&self, account: &AccountKey, secret: &Secret) -> Result<(), SecretStoreError> {
        let entries = split_record(secret.expose().as_bytes(), self.max_entry_bytes);
        let label = account.as_str();
        for (i, bytes) in entries.iter().enumerate().skip(1) {
            self.entries.write_entry(&self.entry_name(account, i), label, bytes)?;
        }
        self.entries
            .write_entry(&self.entry_name(account, 0), label, &entries[0])?;
        // Pieces left from a longer secret (or an interrupted write) follow on contiguously.
        self.delete_pieces_from(account, entries.len())
    }

    fn read(&self, account: &AccountKey) -> Result<Option<Secret>, SecretStoreError> {
        let first_name = self.entry_name(account, 0);
        let Some(first) = self.entries.read_entry(&first_name)? else {
            return Ok(None);
        };
        let (header, piece0) = parse_header(&first).map_err(|reason| SecretStoreError::Corrupt {
            entry: first_name.clone(),
            reason,
        })?;
        let mut pieces = vec![piece0.to_vec()];
        for i in 1..header.count {
            let name = self.entry_name(account, i);
            let piece = self.entries.read_entry(&name)?.ok_or(SecretStoreError::Corrupt {
                entry: name,
                reason: "a piece the first entry names is missing",
            })?;
            pieces.push(piece);
        }
        let joined = pieces.concat();
        check_joined(&header, &joined).map_err(|reason| SecretStoreError::Corrupt {
            entry: first_name.clone(),
            reason,
        })?;
        String::from_utf8(joined)
            .map(|s| Some(Secret::new(s)))
            .map_err(|_| SecretStoreError::Corrupt {
                entry: first_name,
                reason: "joined pieces are not UTF-8",
            })
    }

    fn delete(&self, account: &AccountKey) -> Result<(), SecretStoreError> {
        // Pieces first, the first entry last, so an interrupted delete is retried from the header.
        self.delete_pieces_from(account, 1)?;
        self.entries.delete_entry(&self.entry_name(account, 0))
    }
}

impl<E: EntryStore> ChunkedStore<E> {
    /// Deletes pieces `from`, `from+1`, … up to the first absent one, highest first, so an
    /// interrupted delete leaves the remaining pieces contiguous for the next try.
    fn delete_pieces_from(&self, account: &AccountKey, from: usize) -> Result<(), SecretStoreError> {
        let from = from.max(1);
        let mut end = from;
        while self.entries.read_entry(&self.entry_name(account, end))?.is_some() {
            end += 1;
        }
        for i in (from..end).rev() {
            self.entries.delete_entry(&self.entry_name(account, i))?;
        }
        Ok(())
    }
}

/// The header of a stored secret: piece count, total length and SHA-256 of the whole secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub count: usize,
    pub len: usize,
    pub sha256: [u8; 32],
}

impl Header {
    fn to_text(&self) -> String {
        let hex: String = self.sha256.iter().map(|b| format!("{b:02x}")).collect();
        format!("{HEADER_TAG}{}:{}:{hex}:", self.count, self.len)
    }
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Splits `record` into entries of at most `max_entry_bytes` (at least [`MIN_ENTRY_BYTES`]): the
/// first holds the header `HR1:<n>:<length>:<sha256>:` and the first piece, the others hold the
/// following pieces.
pub fn split_record(record: &[u8], max_entry_bytes: usize) -> Vec<Vec<u8>> {
    assert!(
        max_entry_bytes >= MIN_ENTRY_BYTES,
        "split_record: entry size {max_entry_bytes} below {MIN_ENTRY_BYTES}"
    );
    let digest = sha256(record);
    let header = |count| {
        Header {
            count,
            len: record.len(),
            sha256: digest,
        }
        .to_text()
    };
    let mut count = 1;
    loop {
        let first_cap = max_entry_bytes - header(count).len();
        let needed = if record.len() <= first_cap {
            1
        } else {
            1 + (record.len() - first_cap).div_ceil(max_entry_bytes)
        };
        if needed == count {
            let (head, rest) = record.split_at(record.len().min(first_cap));
            let mut first = header(count).into_bytes();
            first.extend_from_slice(head);
            let mut out = vec![first];
            out.extend(rest.chunks(max_entry_bytes).map(<[u8]>::to_vec));
            return out;
        }
        count = needed;
    }
}

/// The next `:`-terminated field of `rest` as a decimal number, and what follows it.
fn number_field<'a>(rest: &'a [u8], missing: &'static str) -> Result<(usize, &'a [u8]), &'static str> {
    let colon = rest.iter().position(|b| *b == b':').ok_or(missing)?;
    let digits = &rest[..colon];
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return Err(missing);
    }
    let n = std::str::from_utf8(digits)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or(missing)?;
    Ok((n, &rest[colon + 1..]))
}

/// The header and first piece of a first entry.
pub fn parse_header(first: &[u8]) -> Result<(Header, &[u8]), &'static str> {
    let rest = first.strip_prefix(HEADER_TAG.as_bytes()).ok_or("missing header tag")?;
    let (count, rest) = number_field(rest, "header piece count is not a number")?;
    if count == 0 {
        return Err("header piece count is zero");
    }
    let (len, rest) = number_field(rest, "header length is not a number")?;
    if rest.len() < 65 || rest[64] != b':' {
        return Err("header hash is not 64 hex digits");
    }
    let mut sha256 = [0u8; 32];
    for (i, pair) in rest[..64].chunks(2).enumerate() {
        let hex = |b: u8| match b {
            b'0'..=b'9' => Ok(b - b'0'),
            b'a'..=b'f' => Ok(b - b'a' + 10),
            _ => Err("header hash is not 64 lower-case hex digits"),
        };
        sha256[i] = hex(pair[0])? << 4 | hex(pair[1])?;
    }
    Ok((Header { count, len, sha256 }, &rest[65..]))
}

/// Whether `joined` is the secret `header` describes: its length and SHA-256.
fn check_joined(header: &Header, joined: &[u8]) -> Result<(), &'static str> {
    if joined.len() != header.len {
        return Err("joined pieces do not have the length the header names");
    }
    if sha256(joined) != header.sha256 {
        return Err("joined pieces do not have the hash the header names");
    }
    Ok(())
}

/// Joins entries [`split_record`] made back into the record, checking its length and hash.
pub fn join_entries(entries: &[Vec<u8>]) -> Result<Vec<u8>, &'static str> {
    let (first, rest) = entries.split_first().ok_or("no entries")?;
    let (header, piece0) = parse_header(first)?;
    if header.count != entries.len() {
        return Err("piece count does not match the entries");
    }
    let mut out = piece0.to_vec();
    for piece in rest {
        out.extend_from_slice(piece);
    }
    check_joined(&header, &out)?;
    Ok(out)
}
