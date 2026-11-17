//! The legal notice, and whether this user has accepted it.
//!
//! Both the app and `rox-cli` refuse to do anything until the notice has been
//! accepted. Acceptance is recorded per version and per wording, so it is
//! asked for again after every update and whenever the notice changes.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The full notice, as shipped in `LEGAL.md`.
pub const NOTICE: &str = include_str!("../../../LEGAL.md");

/// The version of the software the acceptance applies to.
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

/// Whether this version's notice has been accepted. A missing, unreadable or
/// out-of-date record counts as not accepted.
pub fn is_accepted(path: &Path) -> bool {
    current_acceptance(path).is_some()
}

/// The record of accepting this version's notice, if there is one.
pub fn current_acceptance(path: &Path) -> Option<Acceptance> {
    acceptance_for(path, VERSION, &notice_fingerprint())
}

fn acceptance_for(path: &Path, version: &str, fingerprint: &str) -> Option<Acceptance> {
    let text = fs::read_to_string(path).ok()?;
    let record = serde_json::from_str::<Acceptance>(&text).ok()?;
    (record.version == version && record.notice_sha256 == fingerprint).then_some(record)
}

#[cfg(test)]
fn is_accepted_for(path: &Path, version: &str, fingerprint: &str) -> bool {
    acceptance_for(path, version, fingerprint).is_some()
}

/// Record that the user has accepted this version's notice.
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
    fn an_update_asks_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = acceptance_path(dir.path());
        accept(&path).unwrap();
        assert!(!is_accepted_for(&path, "999.0.0", &notice_fingerprint()));
    }

    #[test]
    fn a_changed_notice_asks_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = acceptance_path(dir.path());
        accept(&path).unwrap();
        assert!(!is_accepted_for(
            &path,
            VERSION,
            &fingerprint("new wording")
        ));
    }

    #[test]
    fn a_damaged_record_is_not_acceptance() {
        let dir = tempfile::tempdir().unwrap();
        let path = acceptance_path(dir.path());
        fs::write(&path, "{ not json").unwrap();
        assert!(!is_accepted(&path));
    }
}
