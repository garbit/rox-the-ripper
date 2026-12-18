//! A record of files moved while organising a folder, so the move can be undone.
//!
//! The journal is saved after every single move. If the app stops halfway,
//! what is on disk in the journal is exactly what was moved.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::mover::{MoveError, MoveOutcome, move_without_replacing};

const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntry {
    pub from: PathBuf,
    pub to: PathBuf,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    pub version: u32,
    /// Names the journal file; sorts by time.
    pub id: String,
    pub created_unix: u64,
    /// The folder that was organised.
    pub scanned_root: PathBuf,
    pub entries: Vec<JournalEntry>,
    /// Set once the journal has been undone, so it is not offered again.
    pub undone: bool,
}

/// What happened to one entry when undoing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum UndoOutcome {
    /// Back where it came from.
    Restored,
    /// No longer at the place it was moved to. Left alone.
    Missing,
    /// The file there now is a different size, so it has been changed or
    /// replaced since. Left alone.
    Changed,
    /// Something now occupies the original location. Left alone.
    Blocked,
    Failed {
        reason: String,
    },
}

impl Journal {
    pub fn new(scanned_root: &Path) -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            version: VERSION,
            // Milliseconds keep two imports in the same second apart.
            id: format!("organise-{:013}", now.as_millis()),
            created_unix: now.as_secs(),
            scanned_root: scanned_root.to_owned(),
            entries: Vec::new(),
            undone: false,
        }
    }

    fn file_in(&self, dir: &Path) -> PathBuf {
        dir.join(format!("{}.json", self.id))
    }

    /// Write the journal into `dir`, replacing its previous version in one step.
    pub fn save(&self, dir: &Path) -> io::Result<PathBuf> {
        let path = self.file_in(dir);
        let json = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        // A lost journal is a lost undo.
        crate::fsutil::write_atomic(&path, json.as_bytes(), crate::fsutil::Access::Normal)?;
        Ok(path)
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        serde_json::from_str(&fs::read_to_string(path)?).map_err(io::Error::other)
    }

    /// The most recent journal in `dir` that has moves and has not been undone.
    pub fn latest(dir: &Path) -> io::Result<Option<Self>> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut journals: Vec<Self> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .filter_map(|path| Self::load(&path).ok())
            .filter(|journal| !journal.undone && !journal.entries.is_empty())
            .collect();
        journals.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(journals.pop())
    }

    /// Put every file back, most recent move first. Anything that is not
    /// exactly as the journal left it is skipped and reported, never forced.
    ///
    /// Nothing is moved if the folder the files came from is not there (a
    /// drive since unplugged): putting them back would make that folder
    /// anew on the computer's own disk instead.
    pub fn undo(&self) -> Vec<(JournalEntry, UndoOutcome)> {
        let unavailable = !self.scanned_root.is_dir();
        self.entries
            .iter()
            .rev()
            .map(|entry| {
                let outcome = if unavailable {
                    UndoOutcome::Failed {
                        reason: format!("{} is not available", self.scanned_root.display()),
                    }
                } else {
                    undo_one(entry)
                };
                (entry.clone(), outcome)
            })
            .collect()
    }
}

fn undo_one(entry: &JournalEntry) -> UndoOutcome {
    let Ok(metadata) = fs::metadata(&entry.to) else {
        return UndoOutcome::Missing;
    };
    if !metadata.is_file() || metadata.len() != entry.size_bytes {
        return UndoOutcome::Changed;
    }
    if entry.from.exists() {
        return UndoOutcome::Blocked;
    }
    match move_without_replacing(&entry.to, &entry.from, &mut |_, _| {}) {
        Ok(MoveOutcome::Renamed | MoveOutcome::Copied) => {
            remove_emptied_folders(&entry.to);
            UndoOutcome::Restored
        }
        Ok(MoveOutcome::AlreadyThere) | Err(MoveError::Conflict(_)) => UndoOutcome::Blocked,
        Err(e) => UndoOutcome::Failed {
            reason: e.to_string(),
        },
    }
}

/// Remove the folders a file was filed into if they are now empty: the season
/// or film folder, then the series folder. `remove_dir` refuses a folder with
/// anything in it, so the library root (which holds its marker) is never removed.
fn remove_emptied_folders(filed: &Path) {
    let mut folder = filed.parent();
    for _ in 0..2 {
        let Some(dir) = folder else { break };
        if fs::remove_dir(dir).is_err() {
            break;
        }
        folder = dir.parent();
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::library::{LIBRARY_MARKER, mark_library_root, move_into_library};

    struct World {
        _dir: TempDir,
        rips: PathBuf,
        library: PathBuf,
        journals: PathBuf,
    }

    fn world() -> World {
        let dir = TempDir::new().unwrap();
        let rips = dir.path().join("rips");
        let library = dir.path().join("Movies");
        fs::create_dir_all(&rips).unwrap();
        fs::create_dir_all(&library).unwrap();
        mark_library_root(&library).unwrap();
        World {
            journals: dir.path().join("journals"),
            _dir: dir,
            rips,
            library,
        }
    }

    /// Move a file into the library and record it, as organising does.
    fn file_and_record(w: &World, journal: &mut Journal, name: &str, target: &str) -> JournalEntry {
        let from = w.rips.join(name);
        fs::create_dir_all(from.parent().unwrap()).unwrap();
        fs::write(&from, format!("contents of {name}")).unwrap();
        let to = w.library.join(target);
        let size_bytes = fs::metadata(&from).unwrap().len();
        move_into_library(&from, &w.library, &to, &mut |_, _| {}).unwrap();
        let entry = JournalEntry {
            from,
            to,
            size_bytes,
        };
        journal.entries.push(entry.clone());
        journal.save(&w.journals).unwrap();
        entry
    }

    #[test]
    fn undo_puts_everything_back_and_tidies_the_library() {
        let w = world();
        let mut journal = Journal::new(&w.rips);
        let a = file_and_record(
            &w,
            &mut journal,
            "HEAT/title_t00.mkv",
            "Heat (1995)/Heat (1995).mkv",
        );
        let b = file_and_record(
            &w,
            &mut journal,
            "FRIENDS_S2_D1/title_t00.mkv",
            "Friends (1994)/Season 02/Friends (1994) S02E01.mkv",
        );
        assert!(!a.from.exists() && a.to.exists());

        let results = journal.undo();

        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|(_, o)| *o == UndoOutcome::Restored));
        assert_eq!(results[0].0, b, "most recent move is undone first");
        assert_eq!(
            fs::read_to_string(&a.from).unwrap(),
            "contents of HEAT/title_t00.mkv"
        );
        assert!(b.from.exists());
        // The library is as it was: only its marker.
        let left: Vec<_> = fs::read_dir(&w.library)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, [LIBRARY_MARKER]);
    }

    #[test]
    fn undo_never_forces_anything() {
        let w = world();
        let mut journal = Journal::new(&w.rips);
        let gone = file_and_record(&w, &mut journal, "a.mkv", "A (2000)/A (2000).mkv");
        let changed = file_and_record(&w, &mut journal, "b.mkv", "B (2000)/B (2000).mkv");
        let blocked = file_and_record(&w, &mut journal, "c.mkv", "C (2000)/C (2000).mkv");
        let fine = file_and_record(&w, &mut journal, "d.mkv", "D (2000)/D (2000).mkv");

        fs::remove_file(&gone.to).unwrap();
        fs::write(&changed.to, "re-encoded since, a different size").unwrap();
        fs::write(&blocked.from, "something new is here now").unwrap();

        let results = journal.undo();
        let outcome = |entry: &JournalEntry| {
            results
                .iter()
                .find(|(e, _)| e == entry)
                .map(|(_, o)| o.clone())
                .unwrap()
        };

        assert_eq!(outcome(&gone), UndoOutcome::Missing);
        assert_eq!(outcome(&changed), UndoOutcome::Changed);
        assert_eq!(outcome(&blocked), UndoOutcome::Blocked);
        assert_eq!(outcome(&fine), UndoOutcome::Restored);
        // Nothing that was skipped has been touched.
        assert!(changed.to.exists());
        assert!(blocked.to.exists());
        assert_eq!(
            fs::read_to_string(&blocked.from).unwrap(),
            "something new is here now"
        );
    }

    #[test]
    fn latest_skips_empty_and_undone_journals() {
        let w = world();
        assert_eq!(Journal::latest(&w.journals).unwrap(), None);

        let mut first = Journal::new(&w.rips);
        first.id = "organise-0000000000001".into();
        file_and_record(&w, &mut first, "a.mkv", "A/A.mkv");

        let mut second = Journal::new(&w.rips);
        second.id = "organise-0000000000002".into();
        file_and_record(&w, &mut second, "b.mkv", "B/B.mkv");

        let mut empty = Journal::new(&w.rips);
        empty.id = "organise-0000000000003".into();
        empty.save(&w.journals).unwrap();

        assert_eq!(Journal::latest(&w.journals).unwrap().unwrap().id, second.id);

        second.undone = true;
        second.save(&w.journals).unwrap();
        assert_eq!(Journal::latest(&w.journals).unwrap().unwrap().id, first.id);

        // A stray non-journal file is ignored.
        fs::write(w.journals.join("notes.json"), "{not a journal").unwrap();
        assert_eq!(Journal::latest(&w.journals).unwrap().unwrap().id, first.id);
    }

    #[test]
    fn round_trips_through_disk() {
        let w = world();
        let mut journal = Journal::new(&w.rips);
        file_and_record(&w, &mut journal, "a.mkv", "A/A.mkv");
        let path = journal.save(&w.journals).unwrap();
        assert_eq!(Journal::load(&path).unwrap(), journal);
        let beside = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(beside, 1, "nothing is left from the writing");
    }

    #[test]
    fn nothing_is_put_back_while_the_original_folder_is_unavailable() {
        let dir = tempfile::TempDir::new().unwrap();
        let library = dir.path().join("Movies");
        std::fs::create_dir_all(&library).unwrap();
        let filed = library.join("Heat (1995).mkv");
        std::fs::write(&filed, b"film").unwrap();
        // The rips were on a drive that has since been unplugged.
        let unplugged = dir.path().join("Volumes/Rips");
        let mut journal = Journal::new(&unplugged);
        journal.entries.push(JournalEntry {
            from: unplugged.join("HEAT/title_t00.mkv"),
            to: filed.clone(),
            size_bytes: 4,
        });

        let outcome = journal.undo();
        assert!(matches!(outcome[0].1, UndoOutcome::Failed { .. }));
        assert!(filed.exists(), "left in the library");
        assert!(!unplugged.exists(), "the missing folder is not made anew");
    }
}
