//! The legal notice, and whether this user has accepted it.
//!
//! Both the app and `rox-cli` refuse to do anything until the notice has been
//! accepted. Acceptance belongs to the notice's wording, not to the version
//! that accepted it: an update that leaves the notice as it was does not ask
//! again, and one that changes it does. The version is kept for the record.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The full notice, as shipped in `LEGAL.md`.
pub const NOTICE: &str = include_str!("../../../LEGAL.md");

/// The version of the software that is running, written into a new
/// acceptance for the record.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The file holding the acceptance, beside the settings file.
pub const FILE_NAME: &str = "legal-acceptance.json";

/// What is written when the user accepts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Acceptance {
    /// The version that was installed when the user accepted.
    pub version: String,
    /// SHA-256 of the notice the user was shown.
    pub notice_sha256: String,
    /// When, in seconds since 1970.
    pub accepted_at: u64,
}

/// The acceptance file for settings kept in `config_dir`.
pub fn acceptance_path(config_dir: &Path) -> PathBuf {
    config_dir.join(FILE_NAME)
}

/// SHA-256 of the notice, in hex.
pub fn notice_fingerprint() -> String {
    fingerprint(NOTICE)
}

fn fingerprint(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether this notice has been accepted, by this version or an earlier one.
/// A missing or unreadable record, or one for different wording, counts as
/// not accepted.
pub fn is_accepted(path: &Path) -> bool {
    current_acceptance(path).is_some()
}

/// The record of accepting this notice, if there is one. Its `version` is
/// the version that was installed then, which may be older than this one.
pub fn current_acceptance(path: &Path) -> Option<Acceptance> {
    acceptance_for(path, &notice_fingerprint())
}

/// Whether a notice was accepted before but its wording has changed since,
/// so it is being asked for again.
pub fn notice_changed(path: &Path) -> bool {
    recorded(path).is_some_and(|record| record.notice_sha256 != notice_fingerprint())
}

fn recorded(path: &Path) -> Option<Acceptance> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str::<Acceptance>(&text).ok()
}

fn acceptance_for(path: &Path, fingerprint: &str) -> Option<Acceptance> {
    recorded(path).filter(|record| record.notice_sha256 == fingerprint)
}

#[cfg(test)]
fn is_accepted_for(path: &Path, fingerprint: &str) -> bool {
    acceptance_for(path, fingerprint).is_some()
}

/// Record that the user has accepted this notice, noting this version.
pub fn accept(path: &Path) -> io::Result<()> {
    let record = Acceptance {
        version: VERSION.to_owned(),
        notice_sha256: notice_fingerprint(),
        accepted_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs()),
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(&record).map_err(io::Error::other)?;
    // Write beside the target, then rename, so a crash never leaves half a file.
    let partial = path.with_extension("json.part");
    fs::write(&partial, text)?;
    fs::rename(&partial, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_is_the_shipped_legal_text() {
        assert!(NOTICE.contains("LEGAL NOTICE AND DISCLAIMER"));
        assert!(NOTICE.contains("no code that decrypts discs"));
    }

    #[test]
    fn nothing_is_accepted_until_the_user_accepts() {
        let dir = tempfile::tempdir().unwrap();
        let path = acceptance_path(dir.path());
        assert!(!is_accepted(&path));
        accept(&path).unwrap();
        assert!(is_accepted(&path));
    }

    #[test]
    fn acceptance_records_the_version_and_the_wording() {
        let dir = tempfile::tempdir().unwrap();
        let path = acceptance_path(dir.path());
        accept(&path).unwrap();
        let record = current_acceptance(&path).unwrap();
        assert_eq!(record.version, VERSION);
        assert_eq!(record.notice_sha256, notice_fingerprint());
    }

    #[test]
    fn an_update_that_keeps_the_wording_does_not_ask_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = acceptance_path(dir.path());
        // Accepted by an older version, with the same notice.
        let older = Acceptance {
            version: "0.0.1".to_owned(),
            notice_sha256: notice_fingerprint(),
            accepted_at: 1_700_000_000,
        };
        fs::write(&path, serde_json::to_string(&older).unwrap()).unwrap();
        assert!(is_accepted(&path));
        // The record keeps the version that accepted it.
        assert_eq!(current_acceptance(&path), Some(older));
    }

    #[test]
    fn a_changed_notice_asks_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = acceptance_path(dir.path());
        accept(&path).unwrap();
        assert!(!is_accepted_for(&path, &fingerprint("new wording")));
    }

    #[test]
    fn an_older_version_that_accepted_other_wording_asks_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = acceptance_path(dir.path());
        let older = Acceptance {
            version: "0.0.1".to_owned(),
            notice_sha256: fingerprint("the old notice"),
            accepted_at: 1_700_000_000,
        };
        fs::write(&path, serde_json::to_string(&older).unwrap()).unwrap();
        assert!(!is_accepted(&path));
        assert!(notice_changed(&path));
    }

    #[test]
    fn a_first_launch_is_not_a_changed_notice() {
        let dir = tempfile::tempdir().unwrap();
        let path = acceptance_path(dir.path());
        assert!(!notice_changed(&path));
        accept(&path).unwrap();
        assert!(!notice_changed(&path));
    }

    #[test]
    fn a_damaged_record_is_not_acceptance() {
        let dir = tempfile::tempdir().unwrap();
        let path = acceptance_path(dir.path());
        fs::write(&path, "{ not json").unwrap();
        assert!(!is_accepted(&path));
    }
}
