//! Jobs on disk, as JSON next to the settings file.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::model::Job;

const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct JobsFile {
    version: u32,
    jobs: Vec<Job>,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("could not read the job list at {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the job list at {path} is not valid: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("could not save the job list to {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// Load the job list. A missing file is an empty list.
pub fn load(path: &Path) -> Result<Vec<Job>, StoreError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => {
            return Err(StoreError::Read {
                path: path.to_owned(),
                source,
            });
        }
    };
    let file: JobsFile = serde_json::from_str(&text).map_err(|source| StoreError::Parse {
        path: path.to_owned(),
        source,
    })?;
    Ok(file.jobs)
}

/// Save the job list, replacing the file in one step.
pub fn save(path: &Path, jobs: &[Job]) -> Result<(), StoreError> {
    let write = || -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temp = path.with_extension("json.tmp");
        let file = JobsFile {
            version: VERSION,
            jobs: jobs.to_vec(),
        };
        let json = serde_json::to_string_pretty(&file).map_err(io::Error::other)?;
        fs::write(&temp, json)?;
        fs::rename(&temp, path)
    };
    write().map_err(|source| StoreError::Write {
        path: path.to_owned(),
        source,
    })
}

/// Move a file that cannot be parsed out of the way, keeping its contents.
/// Returns where it went.
pub fn set_aside(path: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_stem()
        .map_or_else(|| "file".into(), |s| s.to_string_lossy().into_owned());
    let mut aside = path.with_file_name(format!("{name}.invalid.json"));
    let mut n = 1;
    while aside.exists() {
        n += 1;
        aside = path.with_file_name(format!("{name}.invalid-{n}.json"));
    }
    fs::rename(path, &aside)?;
    Ok(aside)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::jobs::model::JobState;

    #[test]
    fn missing_file_is_an_empty_list() {
        let dir = TempDir::new().unwrap();
        assert!(load(&dir.path().join("jobs.json")).unwrap().is_empty());
    }

    #[test]
    fn round_trips() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("nested/jobs.json");
        let mut job = Job::new("1-disc".into(), "DISC".into(), "/staging/1-disc".into(), 42);
        job.state = JobState::NeedsReview;

        save(&path, std::slice::from_ref(&job)).unwrap();

        assert_eq!(load(&path).unwrap(), vec![job]);
        assert!(!path.with_extension("json.tmp").exists());
    }

    #[test]
    fn invalid_file_is_an_error_and_can_be_set_aside() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("jobs.json");
        fs::write(&path, "{not json").unwrap();
        assert!(matches!(load(&path), Err(StoreError::Parse { .. })));

        let aside = set_aside(&path).unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(&aside).unwrap(), "{not json");

        // A second bad file does not replace the first.
        fs::write(&path, "again").unwrap();
        let second = set_aside(&path).unwrap();
        assert_ne!(aside, second);
        assert!(aside.exists());
    }
}
