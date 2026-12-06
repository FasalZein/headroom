//! One Headroom process per app data folder: a lock file held for the life of the process.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;

/// Takes the instance lock in `data` (`instance.lock`); an error names the reason, as another Headroom running on
/// this data. The lock goes with the returned file (process exit included).
pub fn claim(data: &Path) -> Result<File, String> {
    std::fs::create_dir_all(data).map_err(|e| format!("create {}: {e}", data.display()))?;
    let path = data.join("instance.lock");
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("open {}: {e}", path.display()))?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(TryLockError::WouldBlock) => Err(format!("another Headroom runs on {}", data.display())),
        Err(TryLockError::Error(e)) => Err(format!("lock {}: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    // Closure review P1 (cross-process classes): a second process on the same app data cannot take the lock while
    // the first holds it, and can once the first is gone.
    #[test]
    fn second_claim_on_the_same_data_fails_until_the_first_ends() {
        let dir = std::env::temp_dir().join(format!("headroom-instance-{}", std::process::id()));
        let first = super::claim(&dir).expect("first");
        assert!(super::claim(&dir).is_err(), "two instances on one data folder");
        drop(first);
        super::claim(&dir).expect("after the first ended");
        std::fs::remove_dir_all(&dir).expect("clean up");
    }
}
