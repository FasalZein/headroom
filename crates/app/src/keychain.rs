//! The OS keychain backend of the secret store (spec, "Secrets"): `rune::credentials` on macOS
//! (Keychain), Windows (Credential Manager) and Linux (Secret Service).
//!
//! Rune keys a credential by its service name alone, so every entry gets its own service name:
//! `io.github.fasalzein.headroom/<account key>` (and `…#<n>` for the pieces of a secret over
//! 2,560 bytes). The Rune account name is the Account key, so the OS tools show it.

use headroom_core::{ChunkedStore, EntryStore, MAX_ENTRY_BYTES, SecretStoreError};
use rune::credentials::{CredentialError, Credentials};

/// The bundle identifier; also the prefix of every keychain entry.
pub const BUNDLE_ID: &str = "io.github.fasalzein.headroom";

/// [`EntryStore`] over a Rune credential store.
#[derive(Clone, Debug)]
pub struct RuneEntries {
    credentials: Credentials,
}

impl RuneEntries {
    pub fn new(credentials: Credentials) -> Self {
        Self { credentials }
    }

    /// Whether the entries outlive the process (false for Rune's in-memory store).
    pub fn is_persistent(&self) -> bool {
        self.credentials.is_persistent()
    }
}

/// The app's secret store: the platform keychain (Rune's in-memory store in headless runs).
pub fn system_store() -> ChunkedStore<RuneEntries> {
    ChunkedStore::new(RuneEntries::new(Credentials::system()), BUNDLE_ID, MAX_ENTRY_BYTES)
        .expect("the bundle id is a valid secret store prefix")
}

fn store_error(op: &'static str, entry: &str, err: CredentialError) -> SecretStoreError {
    match err {
        CredentialError::Denied => SecretStoreError::Denied {
            entry: entry.to_owned(),
        },
        CredentialError::Unsupported => SecretStoreError::Unsupported,
        other => SecretStoreError::Backend {
            op,
            entry: entry.to_owned(),
            message: other.to_string(),
        },
    }
}

impl EntryStore for RuneEntries {
    fn write_entry(&self, name: &str, label: &str, bytes: &[u8]) -> Result<(), SecretStoreError> {
        self.credentials
            .write(name, label, bytes)
            .map_err(|e| store_error("write", name, e))
    }

    fn read_entry(&self, name: &str) -> Result<Option<Vec<u8>>, SecretStoreError> {
        self.credentials
            .read(name)
            .map(|found| found.map(|c| c.secret().to_vec()))
            .map_err(|e| store_error("read", name, e))
    }

    fn delete_entry(&self, name: &str) -> Result<(), SecretStoreError> {
        self.credentials
            .delete(name)
            .map_err(|e| store_error("delete", name, e))
    }
}
