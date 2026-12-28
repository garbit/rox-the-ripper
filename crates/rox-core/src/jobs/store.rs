//! Jobs on disk, as JSON next to the settings file.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::model::Job;
use crate::fsutil::{Access, write_atomic};

const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct JobsFile {
    version: u32,
    jobs: Vec<Job>,
    /// See [`Saved::tmdb_key_unchecked`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tmdb_key_unchecked: bool,
    /// See [`Saved::filing_paused`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    filing_paused: bool,
}

/// The job list, and what is kept with it about the rips in it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Saved {
    pub jobs: Vec<Job>,
    /// The TMDB key refused for the rips waiting as refused was replaced by
    /// one saved without TMDB checking it, and TMDB has not been asked with
    /// the new one since. Kept so a restart does not say the new key was
    /// refused.
    pub tmdb_key_unchecked: bool,
    /// A person paused all filing, and has not resumed it.
    pub filing_paused: bool,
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
    load_all(path).map(|saved| saved.jobs)
}

/// Load the job list and what is kept with it. A missing file is an empty
/// list.
pub fn load_all(path: &Path) -> Result<Saved, StoreError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Saved::default()),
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
    Ok(Saved {
        jobs: file.jobs,
        tmdb_key_unchecked: file.tmdb_key_unchecked,
        filing_paused: file.filing_paused,
    })
}

/// Save the job list, replacing the file in one step.
pub fn save(path: &Path, jobs: &[Job]) -> Result<(), StoreError> {
    save_all(path, jobs, false, false)
}

/// Save the job list and what is kept with it (see [`Saved`]), replacing
/// the file in one step.
pub fn save_all(
    path: &Path,
    jobs: &[Job],
    tmdb_key_unchecked: bool,
    filing_paused: bool,
) -> Result<(), StoreError> {
    let write = || -> io::Result<()> {
        let file = JobsFile {
            version: VERSION,
            jobs: jobs.to_vec(),
            tmdb_key_unchecked,
            filing_paused,
        };
        let json = serde_json::to_string_pretty(&file).map_err(io::Error::other)?;
        // A torn job list would forget every rip waiting in staging.
        write_atomic(path, json.as_bytes(), Access::Normal)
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
    use crate::jobs::model::{DiscItem, DiscItemKind, DiscItemState, JobState};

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
    fn a_new_tmdb_key_not_yet_checked_is_kept_with_the_jobs() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("jobs.json");
        save_all(&path, &[], true, false).unwrap();
        assert!(load_all(&path).unwrap().tmdb_key_unchecked);
        // Not written at all when there is nothing to say, so the file
        // reads as it always did.
        save(&path, &[]).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("tmdb"));
        assert!(!load_all(&path).unwrap().tmdb_key_unchecked);
    }

    #[test]
    fn filing_paused_is_kept_with_the_jobs() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("jobs.json");
        let mut job = Job::new("1-disc".into(), "DISC".into(), "/staging/1-disc".into(), 42);
        job.state = JobState::Moving;
        job.filing_paused = true;
        job.filing_order = -2;
        job.filing_into = Some("/films/F (2000)/F (2000).mkv".into());
        save_all(&path, std::slice::from_ref(&job), false, true).unwrap();
        let saved = load_all(&path).unwrap();
        assert!(saved.filing_paused);
        assert_eq!(saved.jobs, vec![job]);
        // Not written when there is nothing to say.
        let plain = Job::new("2-disc".into(), "DISC".into(), "/staging/2-disc".into(), 42);
        save(&path, &[plain]).unwrap();
        let written = fs::read_to_string(&path).unwrap();
        assert!(!written.contains("filing_"), "{written}");
    }

    #[test]
    fn what_else_a_films_disc_holds_is_kept_with_its_job() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("jobs.json");
        let mut job = Job::new("1-disc".into(), "DISC".into(), "/staging/1-disc".into(), 42);
        job.state = JobState::Ripping;
        let item = |title_id, kind, name: &str, group: Option<&str>, state| DiscItem {
            title_id,
            kind,
            name: name.to_owned(),
            group: group.map(str::to_owned),
            duration_secs: Some(6949),
            size_bytes: None,
            target: format!("/films/Alien (1979)/{name}.mkv").into(),
            state,
        };
        job.also_on_disc = vec![
            item(
                1,
                DiscItemKind::Cut,
                "Director's Cut",
                None,
                DiscItemState::Copying,
            ),
            item(
                7,
                DiscItemKind::Extra,
                "Making Of",
                Some("Featurette"),
                DiscItemState::Wanted,
            ),
            item(
                8,
                DiscItemKind::Extra,
                "Extra 1",
                None,
                DiscItemState::Copied,
            ),
            item(
                9,
                DiscItemKind::Extra,
                "Extra 2",
                None,
                DiscItemState::Failed,
            ),
            item(
                10,
                DiscItemKind::Extra,
                "Extra 3",
                None,
                DiscItemState::Offered,
            ),
        ];

        save(&path, std::slice::from_ref(&job)).unwrap();

        assert_eq!(load(&path).unwrap(), vec![job]);
    }

    #[test]
    fn a_job_list_from_before_discs_offered_more_still_loads() {
        // As a build without `also_on_disc` wrote a finished film.
        let old = r#"{
  "version": 1,
  "jobs": [
    {
      "id": "1700000000-dvd-video",
      "created_at": 1700000000,
      "finished_at": 1700003600,
      "rip_started_at": 1700000100,
      "ripped_at": 1700003000,
      "state": "done",
      "label": "DVD_VIDEO",
      "disc_name": "The Fisher King",
      "kind": "movie",
      "titles": [
        {
          "title_id": 0,
          "duration_secs": 7909,
          "size_bytes": 7051618304,
          "file": null,
          "target": "/films/The Fisher King (1991) [tmdbid-177]/The Fisher King (1991) [tmdbid-177].mkv"
        }
      ],
      "main_title": 0,
      "candidates": [],
      "choice": {
        "tmdb_id": 177,
        "title": "The Fisher King",
        "year": 1991,
        "poster_path": null
      },
      "review": null,
      "error": null,
      "staging_dir": "/staging/1700000000-dvd-video",
      "target": "/films/The Fisher King (1991) [tmdbid-177]/The Fisher King (1991) [tmdbid-177].mkv",
      "note": null,
      "missing": null,
      "hard_to_read": null,
      "chosen_during_rip": false,
      "keep_for_next_disc": false,
      "doubted": false,
      "joined": false,
      "joined_onto": null,
      "discs": 0,
      "discdb": null,
      "scan_log": null,
      "drive": 0,
      "device": "/dev/rdisk5",
      "drive_since": 1700000000,
      "drive_disc": 1,
      "tv": null,
      "on_the_box": null,
      "left_behind_secs": null,
      "disc_hash": "0123456789ABCDEF",
      "library_root": "/films",
      "in_the_way": null,
      "if_filed": null
    }
  ]
}"#;
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("jobs.json");
        fs::write(&path, old).unwrap();

        let jobs = load(&path).unwrap();

        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].state, JobState::Done);
        assert_eq!(jobs[0].titles.len(), 1);
        assert!(jobs[0].also_on_disc.is_empty());
        // Nor what MakeMKV said about a failure, from before that was kept.
        assert_eq!(jobs[0].error_detail, None);
        // And it is written back without the list, as that build wrote it,
        // so a job list this build has saved still loads in that one.
        save(&path, &jobs).unwrap();
        let written = fs::read_to_string(&path).unwrap();
        assert!(!written.contains("also_on_disc"));
        assert!(!written.contains("error_detail"));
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
