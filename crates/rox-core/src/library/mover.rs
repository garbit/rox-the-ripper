//! Move a finished file into the library without ever losing or replacing data.
//!
//! Rules:
//! - The library folder must exist and carry the marker file. A folder that is
//!   missing (drive unplugged, share unmounted) is never created.
//! - An existing destination is never overwritten.
//! - Across volumes the file is copied, read back and compared before the
//!   source is deleted.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

/// Hidden file that marks a folder as a library chosen by the user.
pub const LIBRARY_MARKER: &str = ".rox-library";

const COPY_BUFFER: usize = 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum MoveError {
    #[error("the library folder {0} is not available")]
    LibraryUnavailable(PathBuf),
    #[error("{0} is not inside the library folder")]
    OutsideLibrary(PathBuf),
    #[error("the file to move is missing: {0}")]
    SourceMissing(PathBuf),
    #[error("a different file already exists at {0}")]
    Conflict(PathBuf),
    #[error("the copy at {0} did not match the original and was removed")]
    VerifyFailed(PathBuf),
    /// The caller asked for the move to stop. Nothing was moved, and the
    /// half-made copy was removed.
    #[error("the move was stopped")]
    Stopped,
    /// The caller asked for the move to wait. Nothing was moved, and the
    /// half-made copy is kept: the next move to the same place carries on
    /// from where it got to.
    #[error("the move was paused")]
    Paused,
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveOutcome {
    /// Moved within one volume.
    Renamed,
    /// Copied to another volume, verified, and the source deleted.
    Copied,
    /// An identical file was already at the destination. The source is left
    /// where it is for the caller to deal with.
    AlreadyThere,
}

/// What a move under way is told to do, each time it asks (see
/// [`move_into_library_unless`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Halt {
    /// Carry on.
    Go,
    /// Give up for now, keeping what has been copied so far, to carry on
    /// from next time: [`MoveError::Paused`].
    Pause,
    /// Give up, and remove what has been copied so far:
    /// [`MoveError::Stopped`].
    Stop,
}

/// Mark `root` as a library folder. The folder must already exist.
pub fn mark_library_root(root: &Path) -> io::Result<()> {
    if !root.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is not a folder", root.display()),
        ));
    }
    let marker = root.join(LIBRARY_MARKER);
    if !marker.exists() {
        fs::write(
            marker,
            "RoxTheRipper files finished rips into this folder.\n",
        )?;
    }
    Ok(())
}

/// Confirm `root` is a reachable, marked library folder.
pub fn check_library_root(root: &Path) -> Result<(), MoveError> {
    if root.is_dir() && root.join(LIBRARY_MARKER).is_file() {
        Ok(())
    } else {
        Err(MoveError::LibraryUnavailable(root.to_owned()))
    }
}

/// Move `source` to `dest`, which must be inside `library_root`.
///
/// `on_progress(done, total)` says how far a cross-volume copy has got, out of
/// the file's size: copying is the first half, checking the copy the second.
pub fn move_into_library(
    source: &Path,
    library_root: &Path,
    dest: &Path,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<MoveOutcome, MoveError> {
    move_into_library_unless(source, library_root, dest, on_progress, &|| Halt::Go)
}

/// [`move_into_library`], given up as soon as `halt` answers other than
/// [`Halt::Go`]: asked throughout a copy across volumes, which is the part
/// that takes minutes. A stopped move leaves the source where it was and no
/// copy behind; a paused one leaves the source and the half-made copy (see
/// [`partial_copy`]), which the next attempt carries on from.
pub fn move_into_library_unless(
    source: &Path,
    library_root: &Path,
    dest: &Path,
    on_progress: &mut dyn FnMut(u64, u64),
    stop: &dyn Fn() -> Halt,
) -> Result<MoveOutcome, MoveError> {
    let part = part_path(dest);
    move_into_library_via(source, library_root, dest, &part, on_progress, stop)
}

/// [`move_into_library_unless`], with the half-made copy at `part` (see
/// [`partial_copy_for`]), which must be beside `dest`. Two moves bound for
/// the same `dest` with parts of their own never carry on from, or remove,
/// each other's.
pub fn move_into_library_via(
    source: &Path,
    library_root: &Path,
    dest: &Path,
    part: &Path,
    on_progress: &mut dyn FnMut(u64, u64),
    stop: &dyn Fn() -> Halt,
) -> Result<MoveOutcome, MoveError> {
    check_library_root(library_root)?;
    let inside = dest.starts_with(library_root)
        && dest != library_root
        && !dest.components().any(|c| c == Component::ParentDir)
        && part.parent() == dest.parent()
        && part != dest;
    if !inside {
        return Err(MoveError::OutsideLibrary(dest.to_owned()));
    }
    move_unless(source, dest, part, on_progress, stop)
}

/// Move `source` to `dest` anywhere on disk, with the same guarantees as a
/// move into the library: an existing `dest` is never replaced, and a copy
/// across volumes is verified before the source is deleted.
pub fn move_without_replacing(
    source: &Path,
    dest: &Path,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<MoveOutcome, MoveError> {
    move_unless(source, dest, &part_path(dest), on_progress, &|| Halt::Go)
}

fn move_unless(
    source: &Path,
    dest: &Path,
    part: &Path,
    on_progress: &mut dyn FnMut(u64, u64),
    stop: &dyn Fn() -> Halt,
) -> Result<MoveOutcome, MoveError> {
    if !source.is_file() {
        return Err(MoveError::SourceMissing(source.to_owned()));
    }

    // On a file system that ignores case (macOS and Windows by default), or
    // folds Unicode forms, `alien.mkv` and `Alien.mkv` are one file: `dest`
    // "exists" because it is `source`. Comparing contents would call it a
    // duplicate and the caller would delete the only copy, so rename it.
    if dest.exists() && same_file(source, dest)? {
        if source.as_os_str() != dest.as_os_str() {
            fs::rename(source, dest)?;
            // Two separate names for one file (hard links left by an earlier
            // move whose last step failed): renaming one onto the other does
            // nothing, so drop the old name. Never when it is the same name
            // spelt differently, which would remove the file itself.
            if listed_exactly(source) {
                fs::remove_file(source)?;
            }
        }
        return Ok(MoveOutcome::Renamed);
    }

    if dest.exists() {
        return if same_contents(source, dest, stop)? {
            Ok(MoveOutcome::AlreadyThere)
        } else {
            Err(MoveError::Conflict(dest.to_owned()))
        };
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }

    let outcome = match place_without_replacing(source, dest)? {
        // The rename took the old name with it: nothing is left to remove.
        Placed::Moved => return Ok(MoveOutcome::Renamed),
        Placed::Linked => MoveOutcome::Renamed,
        Placed::No => {
            copy_verify_place_via(source, dest, part, on_progress, stop)?;
            MoveOutcome::Copied
        }
    };
    // If the original cannot be removed (open in a player, a read-only
    // share), take the new copy back out: a move is all or nothing, so the
    // caller's record of what moved (and undo) stays true.
    if let Err(error) = fs::remove_file(source) {
        let _ = fs::remove_file(dest);
        return Err(error.into());
    }
    Ok(outcome)
}

/// True when `path`'s folder lists an entry spelt exactly like its name,
/// rather than one the file system merely treats as the same.
fn listed_exactly(path: &Path) -> bool {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    fs::read_dir(parent)
        .map(|entries| entries.flatten().any(|e| e.file_name() == name))
        .unwrap_or(false)
}

/// How [`place_without_replacing`] got `source`'s data to `dest`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placed {
    /// `dest` is a second name for the data; `source` is still there.
    Linked,
    /// `source` was renamed to `dest` and is gone.
    Moved,
    /// The two paths are on different volumes, so the caller must copy.
    No,
}

/// Make `dest` refer to `source`'s data on the same volume, failing rather
/// than replacing an existing file.
///
/// A hard link is tried first because creating one is atomic and refuses to
/// replace an existing name on every platform, which a plain rename does not.
fn place_without_replacing(source: &Path, dest: &Path) -> Result<Placed, MoveError> {
    place_by(source, dest, |from, to| fs::hard_link(from, to))
}

/// [`place_without_replacing`], with the hard link made by `link`.
///
/// A volume that cannot hard-link (most network shares, exFAT) still renames
/// within itself in an instant. Copying instead would send a whole film over
/// the network and back, so there the file is renamed, after a look that
/// nothing is at `dest`. Across volumes the rename fails and the answer is
/// [`Placed::No`].
fn place_by(
    source: &Path,
    dest: &Path,
    link: impl Fn(&Path, &Path) -> io::Result<()>,
) -> Result<Placed, MoveError> {
    match link(source, dest) {
        Ok(()) => Ok(Placed::Linked),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            Err(MoveError::Conflict(dest.to_owned()))
        }
        Err(_) => {
            if dest.symlink_metadata().is_ok() {
                return Err(MoveError::Conflict(dest.to_owned()));
            }
            Ok(if fs::rename(source, dest).is_ok() {
                Placed::Moved
            } else {
                Placed::No
            })
        }
    }
}

#[cfg(test)]
fn copy_verify_place(
    source: &Path,
    dest: &Path,
    on_progress: &mut dyn FnMut(u64, u64),
    stop: &dyn Fn() -> Halt,
) -> Result<(), MoveError> {
    copy_verify_place_via(source, dest, &part_path(dest), on_progress, stop)
}

fn copy_verify_place_via(
    source: &Path,
    dest: &Path,
    part: &Path,
    on_progress: &mut dyn FnMut(u64, u64),
    stop: &dyn Fn() -> Halt,
) -> Result<(), MoveError> {
    let total = fs::metadata(source)?.len();
    // A half-made copy left by a pause, or by the app closing part-way, is
    // carried on from. The copy is still read back whole and compared with
    // the whole source, so a join that went wrong is caught; then it is
    // copied once more from the start before the move is given up.
    let mut from_scratch = false;
    loop {
        let kept = if from_scratch {
            let _ = fs::remove_file(part);
            0
        } else {
            kept_bytes(part, total)
        };
        let result = copy_check_place(source, part, dest, kept, total, on_progress, stop);
        match result {
            Ok(()) | Err(MoveError::Paused) => return result,
            Err(MoveError::VerifyFailed(_)) if kept > 0 && !from_scratch => from_scratch = true,
            Err(_) => {
                let _ = fs::remove_file(part);
                return result;
            }
        }
    }
}

/// How much of the copy at `part` can be carried on from: all of it, or
/// none when there is none, it is empty, or it is longer than the file it is
/// a copy of (then it is removed, so the copy can be made afresh).
///
/// An empty one is left when a pause lands between the copy being created
/// and its first write, or the app closes then.
fn kept_bytes(part: &Path, total: u64) -> u64 {
    match fs::symlink_metadata(part) {
        Ok(meta) if meta.is_file() && meta.len() > 0 && meta.len() <= total => meta.len(),
        Ok(_) => {
            let _ = fs::remove_file(part);
            0
        }
        Err(_) => 0,
    }
}

/// Copy `source` to `part` from byte `kept` on, read the whole copy back,
/// and put it at `dest` if it matches.
fn copy_check_place(
    source: &Path,
    part: &Path,
    dest: &Path,
    kept: u64,
    total: u64,
    on_progress: &mut dyn FnMut(u64, u64),
    stop: &dyn Fn() -> Halt,
) -> Result<(), MoveError> {
    // The copy is half the work: reading it back to check it takes as
    // long again, and over a network that is many minutes. Reported as
    // one run, so nothing sits at 100% looking stuck (2026-12-18).
    let source_hash = copy_hashing(
        source,
        part,
        kept,
        &mut |done, total| on_progress(done / 2, total),
        stop,
    )?;
    let copy_hash = hash_file(part, stop, &mut |read| {
        on_progress((total / 2 + read / 2).min(total), total);
    })?;
    on_progress(total, total);
    if copy_hash != source_hash {
        return Err(MoveError::VerifyFailed(dest.to_owned()));
    }
    match place_without_replacing(part, dest)? {
        Placed::Linked => fs::remove_file(part)?,
        Placed::Moved => {}
        // The rename failed; ask again so its reason is reported.
        Placed::No => fs::rename(part, dest)?,
    }
    Ok(())
}

/// Where a copy to `dest` across volumes is made before it is checked: a
/// hidden file beside it. One left by a paused move is carried on from.
pub fn partial_copy(dest: &Path) -> PathBuf {
    part_path(dest)
}

/// Where `owner`'s half-made copy to `dest` is made, for
/// [`move_into_library_via`]: hidden beside it, and its own, so that a copy
/// kept by one rip that is paused is never carried on from, or removed, by
/// another bound for the same file. `owner` is kept to letters, digits and
/// dashes.
pub fn partial_copy_for(dest: &Path, owner: &str) -> PathBuf {
    let name = dest
        .file_name()
        .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
    let owner: String = owner
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    dest.with_file_name(format!(".{name}.{owner}.part"))
}

fn part_path(dest: &Path) -> PathBuf {
    let name = dest
        .file_name()
        .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
    dest.with_file_name(format!(".{name}.part"))
}

fn halted(stop: &dyn Fn() -> Halt) -> Result<(), MoveError> {
    match stop() {
        Halt::Go => Ok(()),
        Halt::Pause => Err(MoveError::Paused),
        Halt::Stop => Err(MoveError::Stopped),
    }
}

type Hash = [u8; 32];

/// Copy `source` to `dest`, the first `kept` bytes of which are there
/// already, and say what the whole of `source` hashes to.
fn copy_hashing(
    source: &Path,
    dest: &Path,
    kept: u64,
    on_progress: &mut dyn FnMut(u64, u64),
    stop: &dyn Fn() -> Halt,
) -> Result<Hash, MoveError> {
    let mut input = File::open(source)?;
    let total = input.metadata()?.len();
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; COPY_BUFFER];
    let mut done = 0u64;
    // What was copied before is read from the source, not the copy: the
    // copy is checked against this hash once it is whole.
    while done < kept {
        halted(stop)?;
        let want = COPY_BUFFER.min((kept - done) as usize);
        let n = input.read(&mut buffer[..want])?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
        done += n as u64;
    }
    let mut output = if kept > 0 {
        let mut output = fs::OpenOptions::new().write(true).open(dest)?;
        output.set_len(done)?;
        output.seek(SeekFrom::Start(done))?;
        on_progress(done, total);
        output
    } else {
        File::create_new(dest)?
    };
    loop {
        halted(stop)?;
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        output.write_all(&buffer[..n])?;
        hasher.update(&buffer[..n]);
        done += n as u64;
        on_progress(done, total);
    }
    crate::fsutil::sync_file(&output)?;
    Ok(hasher.finalize().into())
}

fn hash_file(
    path: &Path,
    stop: &dyn Fn() -> Halt,
    on_read: &mut dyn FnMut(u64),
) -> Result<Hash, MoveError> {
    let mut input = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; COPY_BUFFER];
    let mut read = 0u64;
    loop {
        halted(stop)?;
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
        read += n as u64;
        on_read(read);
    }
    Ok(hasher.finalize().into())
}

/// True when two paths name the same file on disk.
pub fn same_file(a: &Path, b: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (a, b) = (fs::metadata(a)?, fs::metadata(b)?);
        Ok(a.dev() == b.dev() && a.ino() == b.ino())
    }
    #[cfg(windows)]
    {
        // Asks the disk which file each name opens, so two names for one
        // file (hard links) count as the same, as they do above.
        ::same_file::is_same_file(a, b)
    }
    #[cfg(not(any(unix, windows)))]
    {
        Ok(fs::canonicalize(a)? == fs::canonicalize(b)?)
    }
}

fn same_contents(a: &Path, b: &Path, stop: &dyn Fn() -> Halt) -> Result<bool, MoveError> {
    if fs::metadata(a)?.len() != fs::metadata(b)?.len() {
        return Ok(false);
    }
    Ok(hash_file(a, stop, &mut |_| {})? == hash_file(b, stop, &mut |_| {})?)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    struct Setup {
        _dir: TempDir,
        staging: PathBuf,
        library: PathBuf,
    }

    fn setup() -> Setup {
        let dir = TempDir::new().unwrap();
        let staging = dir.path().join("staging");
        let library = dir.path().join("Movies");
        fs::create_dir_all(&staging).unwrap();
        fs::create_dir_all(&library).unwrap();
        mark_library_root(&library).unwrap();
        Setup {
            _dir: dir,
            staging,
            library,
        }
    }

    fn file(dir: &Path, name: &str, contents: &[u8]) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, contents).unwrap();
        path
    }

    fn no_progress() -> impl FnMut(u64, u64) {
        |_, _| {}
    }

    #[test]
    fn moves_and_creates_folders_below_the_library() {
        let s = setup();
        let source = file(&s.staging, "title_t00.mkv", b"film");
        let dest = s
            .library
            .join("Heat (1995) [tmdbid-949]/Heat (1995) [tmdbid-949].mkv");

        let outcome = move_into_library(&source, &s.library, &dest, &mut no_progress()).unwrap();

        assert_eq!(outcome, MoveOutcome::Renamed);
        assert!(!source.exists());
        assert_eq!(fs::read(&dest).unwrap(), b"film");
    }

    #[test]
    fn a_change_of_case_only_renames_and_keeps_the_file() {
        let dir = TempDir::new().unwrap();
        let from = dir.path().join("alien (1979).mkv");
        fs::write(&from, b"the only copy").unwrap();
        let to = dir.path().join("Alien (1979).mkv");

        let outcome = move_without_replacing(&from, &to, &mut |_, _| {}).unwrap();
        assert_eq!(outcome, MoveOutcome::Renamed);
        assert_eq!(fs::read(&to).unwrap(), b"the only copy");
        let names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["Alien (1979).mkv"], "renamed, not copied or lost");
    }

    #[cfg(unix)]
    #[test]
    fn a_move_whose_original_cannot_be_removed_leaves_no_copy() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let locked = dir.path().join("read-only");
        fs::create_dir(&locked).unwrap();
        let from = locked.join("film.mkv");
        fs::write(&from, b"film").unwrap();
        // A folder that cannot be written: its files cannot be removed.
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        let to = dir.path().join("library/film.mkv");

        let result = move_without_replacing(&from, &to, &mut |_, _| {});
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(result.is_err());
        assert!(from.exists(), "the original is untouched");
        assert!(!to.exists(), "no copy is left in the library");
    }

    #[test]
    fn a_second_name_for_the_same_file_is_tidied_away() {
        let dir = TempDir::new().unwrap();
        let from = dir.path().join("staging.mkv");
        fs::write(&from, b"film").unwrap();
        let to = dir.path().join("Film (2001).mkv");
        fs::hard_link(&from, &to).unwrap();
        assert_eq!(
            move_without_replacing(&from, &to, &mut |_, _| {}).unwrap(),
            MoveOutcome::Renamed
        );
        assert!(!from.exists());
        assert_eq!(fs::read(&to).unwrap(), b"film");
    }

    #[test]
    fn never_overwrites_a_different_file() {
        let s = setup();
        let source = file(&s.staging, "a.mkv", b"new rip");
        let dest = file(&s.library, "Film.mkv", b"existing");

        let result = move_into_library(&source, &s.library, &dest, &mut no_progress());

        assert!(matches!(result, Err(MoveError::Conflict(_))));
        assert_eq!(fs::read(&dest).unwrap(), b"existing");
        assert_eq!(fs::read(&source).unwrap(), b"new rip");
    }

    #[test]
    fn identical_destination_is_reported_and_source_kept() {
        let s = setup();
        let source = file(&s.staging, "a.mkv", b"same bytes");
        let dest = file(&s.library, "Film.mkv", b"same bytes");

        let outcome = move_into_library(&source, &s.library, &dest, &mut no_progress()).unwrap();

        assert_eq!(outcome, MoveOutcome::AlreadyThere);
        assert!(source.exists());
        assert!(dest.exists());
    }

    #[test]
    fn unmarked_or_missing_library_is_unavailable_and_not_created() {
        let s = setup();
        let source = file(&s.staging, "a.mkv", b"film");

        let missing = s.staging.join("NotMounted");
        let result = move_into_library(
            &source,
            &missing,
            &missing.join("Film.mkv"),
            &mut no_progress(),
        );
        assert!(matches!(result, Err(MoveError::LibraryUnavailable(_))));
        assert!(!missing.exists(), "a missing library must never be created");

        fs::remove_file(s.library.join(LIBRARY_MARKER)).unwrap();
        let result = move_into_library(
            &source,
            &s.library,
            &s.library.join("Film.mkv"),
            &mut no_progress(),
        );
        assert!(matches!(result, Err(MoveError::LibraryUnavailable(_))));
        assert!(source.exists());
    }

    #[test]
    fn destination_must_be_inside_the_library() {
        let s = setup();
        let source = file(&s.staging, "a.mkv", b"film");
        for dest in [
            s.staging.join("elsewhere.mkv"),
            s.library.join("../escape.mkv"),
            s.library.clone(),
        ] {
            let result = move_into_library(&source, &s.library, &dest, &mut no_progress());
            assert!(
                matches!(result, Err(MoveError::OutsideLibrary(_))),
                "{}",
                dest.display()
            );
        }
        assert!(source.exists());
    }

    #[test]
    fn missing_source() {
        let s = setup();
        let result = move_into_library(
            &s.staging.join("gone.mkv"),
            &s.library,
            &s.library.join("Film.mkv"),
            &mut no_progress(),
        );
        assert!(matches!(result, Err(MoveError::SourceMissing(_))));
    }

    #[test]
    fn copy_path_verifies_reports_progress_and_leaves_no_part_file() {
        let s = setup();
        let contents: Vec<u8> = (0..3 * COPY_BUFFER + 17).map(|i| (i % 251) as u8).collect();
        let source = file(&s.staging, "big.mkv", &contents);
        let dest = s.library.join("Big.mkv");

        let mut reports = Vec::new();
        copy_verify_place(
            &source,
            &dest,
            &mut |done, total| reports.push((done, total)),
            &|| Halt::Go,
        )
        .unwrap();

        assert_eq!(fs::read(&dest).unwrap(), contents);
        assert!(
            source.exists(),
            "the copy step alone never deletes the source"
        );
        assert!(!part_path(&dest).exists());
        let total = contents.len() as u64;
        assert_eq!(reports.last(), Some(&(total, total)));
        assert!(reports.len() >= 8, "the copy and the check both report");
        assert!(reports.is_sorted(), "it never goes backwards");
        // The copy alone is half the work: the check still to come is not
        // spent at 100%.
        let copied = reports
            .iter()
            .filter(|(done, _)| *done <= total / 2)
            .count();
        assert!(copied >= 4 && copied < reports.len() - 3);
    }

    #[test]
    fn a_stopped_copy_leaves_the_source_and_nothing_else() {
        use std::cell::Cell;
        let s = setup();
        let contents = vec![9u8; 4 * COPY_BUFFER];
        let source = file(&s.staging, "big.mkv", &contents);
        let dest = s.library.join("Big.mkv");

        // Asked to stop once the copy is half done.
        let half = Cell::new(false);
        let result = copy_verify_place(
            &source,
            &dest,
            &mut |done, total| half.set(done * 2 >= total),
            &|| if half.get() { Halt::Stop } else { Halt::Go },
        );

        assert!(matches!(result, Err(MoveError::Stopped)), "{result:?}");
        assert_eq!(fs::read(&source).unwrap(), contents);
        assert!(!dest.exists());
        assert!(!part_path(&dest).exists());
    }

    /// Copies `source` to `dest` until half is done, then answers `how`.
    fn copy_until_half(source: &Path, dest: &Path, how: Halt) -> Result<(), MoveError> {
        use std::cell::Cell;
        let half = Cell::new(false);
        copy_verify_place(
            source,
            dest,
            &mut |done, total| half.set(half.get() || done * 4 >= total),
            &|| if half.get() { how } else { Halt::Go },
        )
    }

    fn film_bytes(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn a_paused_copy_keeps_what_it_copied_and_carries_on_from_there() {
        let s = setup();
        let contents = film_bytes(6 * COPY_BUFFER + 123);
        let source = file(&s.staging, "big.mkv", &contents);
        let dest = s.library.join("Big.mkv");

        let result = copy_until_half(&source, &dest, Halt::Pause);
        assert!(matches!(result, Err(MoveError::Paused)), "{result:?}");
        assert!(!dest.exists());
        let kept = fs::metadata(part_path(&dest)).unwrap().len();
        assert!(kept > 0 && kept < contents.len() as u64, "kept {kept}");
        assert_eq!(fs::read(&source).unwrap(), contents);

        // Carried on: the copy only sends what was not there yet.
        let mut first = None;
        copy_verify_place(
            &source,
            &dest,
            &mut |done, _| {
                first.get_or_insert(done);
            },
            &|| Halt::Go,
        )
        .unwrap();
        assert_eq!(first, Some(kept / 2), "it starts where it stopped");
        assert_eq!(fs::read(&dest).unwrap(), contents);
        assert!(!part_path(&dest).exists());
    }

    #[test]
    fn a_kept_copy_that_does_not_match_is_copied_again_from_the_start() {
        let s = setup();
        let contents = film_bytes(3 * COPY_BUFFER + 9);
        let source = file(&s.staging, "big.mkv", &contents);
        let dest = s.library.join("Big.mkv");
        // As if left by another file bound for the same name.
        file(&s.library, ".Big.mkv.part", &vec![7u8; COPY_BUFFER + 1]);

        copy_verify_place(&source, &dest, &mut no_progress(), &|| Halt::Go).unwrap();

        assert_eq!(fs::read(&dest).unwrap(), contents);
        assert!(!part_path(&dest).exists());
    }

    #[test]
    fn a_whole_kept_copy_with_a_wrong_byte_is_caught() {
        let s = setup();
        let contents = film_bytes(2 * COPY_BUFFER + 9);
        let source = file(&s.staging, "big.mkv", &contents);
        let dest = s.library.join("Big.mkv");
        let mut wrong = contents.clone();
        wrong[5] ^= 1;
        file(&s.library, ".Big.mkv.part", &wrong);

        copy_verify_place(&source, &dest, &mut no_progress(), &|| Halt::Go).unwrap();

        assert_eq!(fs::read(&dest).unwrap(), contents);
    }

    #[test]
    fn an_empty_kept_copy_is_made_afresh() {
        let s = setup();
        let contents = film_bytes(COPY_BUFFER + 9);
        let source = file(&s.staging, "big.mkv", &contents);
        let dest = s.library.join("Big.mkv");
        file(&s.library, ".Big.mkv.part", b"");

        copy_verify_place(&source, &dest, &mut no_progress(), &|| Halt::Go).unwrap();

        assert_eq!(fs::read(&dest).unwrap(), contents);
        assert!(!part_path(&dest).exists());
    }

    #[test]
    fn a_pause_before_the_first_write_can_be_carried_on_from() {
        let s = setup();
        let contents = film_bytes(COPY_BUFFER + 9);
        let source = file(&s.staging, "big.mkv", &contents);
        let dest = s.library.join("Big.mkv");

        let result = copy_verify_place(&source, &dest, &mut no_progress(), &|| Halt::Pause);
        assert!(matches!(result, Err(MoveError::Paused)), "{result:?}");

        copy_verify_place(&source, &dest, &mut no_progress(), &|| Halt::Go).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), contents);
        assert!(!part_path(&dest).exists());
    }

    #[test]
    fn a_kept_copy_longer_than_the_file_is_thrown_away() {
        let s = setup();
        let contents = film_bytes(COPY_BUFFER + 9);
        let source = file(&s.staging, "big.mkv", &contents);
        let dest = s.library.join("Big.mkv");
        let mut longer = contents.clone();
        longer.extend_from_slice(b"more");
        file(&s.library, ".Big.mkv.part", &longer);

        let mut first = None;
        copy_verify_place(
            &source,
            &dest,
            &mut |done, _| {
                first.get_or_insert(done);
            },
            &|| Halt::Go,
        )
        .unwrap();

        assert!(first.unwrap() < COPY_BUFFER as u64, "copied from the start");
        assert_eq!(fs::read(&dest).unwrap(), contents);
    }

    #[test]
    fn stopping_a_carried_on_copy_removes_what_was_kept() {
        let s = setup();
        let contents = film_bytes(6 * COPY_BUFFER);
        let source = file(&s.staging, "big.mkv", &contents);
        let dest = s.library.join("Big.mkv");
        assert!(matches!(
            copy_until_half(&source, &dest, Halt::Pause),
            Err(MoveError::Paused)
        ));
        assert!(part_path(&dest).exists());

        let result = copy_verify_place(&source, &dest, &mut no_progress(), &|| Halt::Stop);

        assert!(matches!(result, Err(MoveError::Stopped)), "{result:?}");
        assert!(!part_path(&dest).exists());
        assert!(!dest.exists());
        assert_eq!(fs::read(&source).unwrap(), contents);
    }

    #[test]
    fn a_copy_that_fails_its_check_once_more_from_the_start_is_given_up() {
        let s = setup();
        let source = file(&s.staging, "a.mkv", b"filmfilm");
        let dest = s.library.join("Film.mkv");
        let part = part_path(&dest);
        file(&s.library, ".Film.mkv.part", b"fi");
        // Every copy is spoilt once it is made, before it is read back.
        let mut spoilt = 0;
        let result = copy_verify_place(
            &source,
            &dest,
            &mut |done, total| {
                if done * 2 == total {
                    spoilt += 1;
                    fs::write(&part, b"spoiled!").unwrap();
                }
            },
            &|| Halt::Go,
        );
        assert!(
            matches!(result, Err(MoveError::VerifyFailed(_))),
            "{result:?}"
        );
        assert_eq!(spoilt, 2, "carried on, then once from the start, no more");
        assert!(!part.exists());
        assert!(!dest.exists());
        assert!(source.exists());
    }

    #[test]
    fn copy_path_refuses_to_replace_and_cleans_up() {
        let s = setup();
        let source = file(&s.staging, "a.mkv", b"new rip");
        let dest = file(&s.library, "Film.mkv", b"existing");

        let result = copy_verify_place(&source, &dest, &mut no_progress(), &|| Halt::Go);

        assert!(matches!(result, Err(MoveError::Conflict(_))));
        assert_eq!(fs::read(&dest).unwrap(), b"existing");
        assert!(!part_path(&dest).exists());
    }

    #[test]
    fn marking_requires_an_existing_folder() {
        let s = setup();
        assert!(mark_library_root(&s.staging.join("nope")).is_err());
        assert!(!s.staging.join("nope").exists());
        // Marking twice is harmless.
        mark_library_root(&s.library).unwrap();
        check_library_root(&s.library).unwrap();
    }

    fn no_links(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    #[test]
    fn a_volume_without_hard_links_renames_instead_of_copying() {
        let s = setup();
        let source = file(&s.library, "old.mkv", b"film");
        let dest = s.library.join("new.mkv");

        assert_eq!(place_by(&source, &dest, no_links).unwrap(), Placed::Moved);

        assert!(!source.exists());
        assert_eq!(fs::read(&dest).unwrap(), b"film");
    }

    #[test]
    fn a_rename_without_hard_links_replaces_nothing() {
        let s = setup();
        let source = file(&s.library, "old.mkv", b"film");
        let dest = file(&s.library, "new.mkv", b"another film");

        let result = place_by(&source, &dest, no_links);

        assert!(matches!(result, Err(MoveError::Conflict(_))));
        assert_eq!(fs::read(&source).unwrap(), b"film");
        assert_eq!(fs::read(&dest).unwrap(), b"another film");
    }

    /// A rename within a share must not copy the file there and back:
    /// `ROX_TEST_SHARE=/Volumes/media cargo test -p rox-core within_a_share -- --ignored`
    #[test]
    #[ignore = "needs a mounted network share named by ROX_TEST_SHARE"]
    fn a_file_is_renamed_within_a_share() {
        let share = PathBuf::from(std::env::var_os("ROX_TEST_SHARE").expect("ROX_TEST_SHARE"));
        let folder = TempDir::with_prefix_in(".rox-test-", &share).unwrap();
        let source = folder.path().join("Old (1999)").join("Old (1999).mkv");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, vec![7u8; COPY_BUFFER + 5]).unwrap();
        let dest = folder.path().join("New (2000)").join("New (2000).mkv");

        let outcome = move_without_replacing(&source, &dest, &mut |_, _| {
            panic!("a rename within a share copied the file")
        })
        .unwrap();

        assert_eq!(outcome, MoveOutcome::Renamed);
        assert!(!source.exists());
        assert_eq!(fs::metadata(&dest).unwrap().len(), (COPY_BUFFER + 5) as u64);

        // And nothing already there is replaced.
        let other = folder.path().join("other.mkv");
        fs::write(&other, b"different").unwrap();
        let clash = move_without_replacing(&other, &dest, &mut |_, _| {});
        assert!(matches!(clash, Err(MoveError::Conflict(_))));
        assert!(other.exists());
    }

    /// Network shares refuse things a local disk allows (hard links, macOS's
    /// full flush). Point `ROX_TEST_SHARE` at a folder on one to try a real move:
    /// `ROX_TEST_SHARE=/Volumes/media cargo test -p rox-core onto_a_share -- --ignored`
    #[test]
    #[ignore = "needs a mounted network share named by ROX_TEST_SHARE"]
    fn a_file_is_moved_onto_a_share() {
        let share = PathBuf::from(std::env::var_os("ROX_TEST_SHARE").expect("ROX_TEST_SHARE"));
        let local = TempDir::new().unwrap();
        let folder = TempDir::with_prefix_in(".rox-test-", &share).unwrap();
        let source = local.path().join("film.mkv");
        fs::write(&source, vec![7u8; 3 * COPY_BUFFER + 5]).unwrap();
        let dest = folder.path().join("Film (2000)").join("Film (2000).mkv");

        let outcome = move_without_replacing(&source, &dest, &mut |_, _| {}).unwrap();

        assert_eq!(outcome, MoveOutcome::Copied);
        assert!(!source.exists());
        assert_eq!(
            fs::metadata(&dest).unwrap().len(),
            (3 * COPY_BUFFER + 5) as u64
        );
        assert!(!part_path(&dest).exists());
    }
}
