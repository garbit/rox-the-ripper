//! Join a film that came on several discs into one file.
//!
//! Each disc is ripped to a file of its own. The next part is appended to
//! the film already in the library with MKVToolNix's `mkvmerge`, which
//! copies the streams as they are: nothing is re-encoded. The joined file
//! is made beside the new part (in staging), checked for length, and only
//! then put in the film's place. Until that last step the library's file
//! is not touched, and if the step fails it is put back.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::mover::{MoveError, move_without_replacing};
use crate::media::probe;

/// How far the joined file's length may be from the sum of its parts.
const LENGTH_SLACK_SECS: u32 = 5;

/// A disc this much longer or shorter than the film filed under its name
/// is not the same disc again: it is another part, or another cut.
const ANOTHER_PART_SECS: u32 = 5 * 60;

#[derive(Debug, thiserror::Error)]
pub enum JoinError {
    #[error(
        "MKVToolNix is needed to join discs and was not found. Install it (`brew install mkvtoolnix` on a Mac), then try again"
    )]
    ToolMissing,
    #[error("could not read the length of {0}")]
    LengthUnknown(PathBuf),
    #[error(
        "These two rips can't be joined: their picture, sound and subtitle tracks are not the same, so this rip is probably not the rest of the film (a long bonus feature can be ripped in its place). Discard it and put the disc in again"
    )]
    Unlike,
    #[error("mkvmerge could not join the files: {0}")]
    Failed(String),
    #[error(
        "the joined file came out {joined} seconds long where {expected} were expected, so the library was left as it was"
    )]
    WrongLength { joined: u32, expected: u32 },
    #[error("could not put the joined file in the library: {0}")]
    Place(#[from] MoveError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Locate `mkvmerge`: where Homebrew and the usual installers put it, else
/// the `PATH`. (An app started from the Dock does not get a shell's `PATH`,
/// so Homebrew's folders are named outright.)
pub fn find_mkvmerge() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "mkvmerge.exe"
    } else {
        "mkvmerge"
    };
    let mut places: Vec<PathBuf> = Vec::new();
    if cfg!(target_os = "macos") {
        places.push("/opt/homebrew/bin/mkvmerge".into());
        places.push("/usr/local/bin/mkvmerge".into());
        places.push("/Applications/MKVToolNix.app/Contents/MacOS/mkvmerge".into());
    } else if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(base) = std::env::var_os(var) {
                places.push(PathBuf::from(base).join("MKVToolNix").join(name));
            }
        }
    } else {
        places.push("/usr/bin/mkvmerge".into());
        places.push("/usr/local/bin/mkvmerge".into());
    }
    if let Some(path) = std::env::var_os("PATH") {
        places.extend(std::env::split_paths(&path).map(|dir| dir.join(name)));
    }
    places.into_iter().find(|p| p.is_file())
}

/// A video file's running time, if it says.
pub fn length_secs(path: &Path) -> Option<u32> {
    probe(path).ok()?.duration_secs
}

/// True when a filed film that runs `filed_secs` and a disc whose main
/// title runs `disc_secs` are clearly different lengths. Unknown lengths
/// say nothing.
pub fn differs_in_length(filed_secs: Option<u32>, disc_secs: Option<u32>) -> bool {
    match (filed_secs, disc_secs) {
        (Some(filed), Some(disc)) => filed.abs_diff(disc) > ANOTHER_PART_SECS,
        _ => false,
    }
}

/// Append `part` to `film`, leaving one file at `film` and none at `part`.
/// The joined file is made in `work_dir` first. Returns the new length in
/// seconds. This takes minutes: the whole film is written out again.
pub fn append_part(
    mkvmerge: &Path,
    film: &Path,
    part: &Path,
    work_dir: &Path,
) -> Result<u32, JoinError> {
    append_part_with(film, part, work_dir, &length_secs, &|out, first, second| {
        run_mkvmerge(mkvmerge, out, first, second)
    })
}

fn run_mkvmerge(mkvmerge: &Path, out: &Path, first: &Path, second: &Path) -> Result<(), JoinError> {
    let output = Command::new(mkvmerge)
        .arg("--output")
        .arg(out)
        .arg(first)
        .arg("+")
        .arg(second)
        .output()?;
    // 0 is success and 1 is success with warnings; 2 means no usable file.
    if matches!(output.status.code(), Some(0 | 1)) {
        return Ok(());
    }
    // mkvmerge says what went wrong on its standard output.
    let said = String::from_utf8_lossy(&output.stdout);
    if unlike_tracks(&said) {
        return Err(JoinError::Unlike);
    }
    let reason = said
        .lines()
        .rev()
        .find(|line| line.starts_with("Error"))
        .or_else(|| said.lines().rev().find(|line| !line.trim().is_empty()))
        .unwrap_or("it gave no reason")
        .trim()
        .to_owned();
    Err(JoinError::Failed(reason))
}

/// True when mkvmerge refused because a track of one file has no track of
/// the same kind and format to follow in the other.
fn unlike_tracks(said: &str) -> bool {
    said.lines().any(|line| {
        line.starts_with("Error")
            && (line.contains("cannot be appended") || line.contains("formats do not match"))
    })
}

type Joiner<'a> = &'a dyn Fn(&Path, &Path, &Path) -> Result<(), JoinError>;

/// [`append_part`], with the length reading and the join itself passed in.
fn append_part_with(
    film: &Path,
    part: &Path,
    work_dir: &Path,
    length: &dyn Fn(&Path) -> Option<u32>,
    join: Joiner<'_>,
) -> Result<u32, JoinError> {
    let unknown = |path: &Path| JoinError::LengthUnknown(path.to_owned());
    let expected =
        length(film).ok_or_else(|| unknown(film))? + length(part).ok_or_else(|| unknown(part))?;

    fs::create_dir_all(work_dir)?;
    let joined = work_dir.join("joined.mkv");
    let _ = fs::remove_file(&joined);
    let made = join(&joined, film, part).and_then(|()| {
        let got = length(&joined).ok_or_else(|| unknown(&joined))?;
        if got.abs_diff(expected) > LENGTH_SLACK_SECS {
            return Err(JoinError::WrongLength {
                joined: got,
                expected,
            });
        }
        Ok(got)
    });
    let got = match made {
        Ok(got) => got,
        Err(error) => {
            let _ = fs::remove_file(&joined);
            return Err(error);
        }
    };

    // Swap it in: the old file steps aside under a hidden name, and comes
    // back if the joined one cannot be put in its place.
    let aside = aside_path(film);
    fs::rename(film, &aside)?;
    if let Err(error) = move_without_replacing(&joined, film, &mut |_, _| {}) {
        let _ = fs::rename(&aside, film);
        let _ = fs::remove_file(&joined);
        return Err(error.into());
    }
    let _ = fs::remove_file(&aside);
    let _ = fs::remove_file(part);
    Ok(got)
}

fn aside_path(film: &Path) -> PathBuf {
    let name = film
        .file_name()
        .map_or_else(|| "film".into(), |n| n.to_string_lossy().into_owned());
    film.with_file_name(format!(".{name}.before-join"))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    struct Bench {
        _dir: TempDir,
        film: PathBuf,
        part: PathBuf,
        work: PathBuf,
    }

    fn bench() -> Bench {
        let dir = TempDir::new().unwrap();
        let library = dir.path().join("library/Film (2000)");
        let work = dir.path().join("staging/job");
        fs::create_dir_all(&library).unwrap();
        fs::create_dir_all(&work).unwrap();
        let film = library.join("Film (2000).mkv");
        let part = work.join("title_t00.mkv");
        fs::write(&film, b"one").unwrap();
        fs::write(&part, b"two").unwrap();
        Bench {
            _dir: dir,
            film,
            part,
            work,
        }
    }

    /// A stand-in for a file's length: one "second" per byte.
    fn bytes(path: &Path) -> Option<u32> {
        fs::metadata(path).ok().map(|m| m.len() as u32)
    }

    fn glue(out: &Path, first: &Path, second: &Path) -> Result<(), JoinError> {
        let mut all = fs::read(first)?;
        all.extend(fs::read(second)?);
        Ok(fs::write(out, all)?)
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn files_with_different_tracks_are_told_apart_from_other_failures() {
        assert!(unlike_tracks(
            "Error: The track number 2 from the file 'b.mkv' cannot be appended to the track number 2 from the file 'a.mkv'. The formats do not match."
        ));
        assert!(!unlike_tracks(
            "Error: The file 'a.mkv' could not be opened for reading."
        ));
    }

    #[test]
    fn the_next_part_is_joined_onto_the_film() {
        let b = bench();

        let length = append_part_with(&b.film, &b.part, &b.work, &bytes, &glue).unwrap();

        assert_eq!(length, 6);
        assert_eq!(fs::read(&b.film).unwrap(), b"onetwo");
        assert!(!b.part.exists());
        assert_eq!(names_in(b.film.parent().unwrap()), ["Film (2000).mkv"]);
        assert!(names_in(&b.work).is_empty());
    }

    #[test]
    fn a_join_of_the_wrong_length_changes_nothing() {
        let b = bench();
        let short = |out: &Path, first: &Path, _: &Path| -> Result<(), JoinError> {
            Ok(fs::write(out, fs::read(first)?)?)
        };
        // Lengths a minute apart per byte, so the missing part shows.
        let minutes = |path: &Path| bytes(path).map(|b| b * 60);

        let result = append_part_with(&b.film, &b.part, &b.work, &minutes, &short);

        assert!(matches!(result, Err(JoinError::WrongLength { .. })));
        assert_eq!(fs::read(&b.film).unwrap(), b"one");
        assert_eq!(fs::read(&b.part).unwrap(), b"two");
        assert_eq!(names_in(&b.work), ["title_t00.mkv"]);
    }

    #[test]
    fn a_failed_join_changes_nothing() {
        let b = bench();
        let fails = |_: &Path, _: &Path, _: &Path| -> Result<(), JoinError> {
            Err(JoinError::Failed("no".into()))
        };

        let result = append_part_with(&b.film, &b.part, &b.work, &bytes, &fails);

        assert!(matches!(result, Err(JoinError::Failed(_))));
        assert_eq!(fs::read(&b.film).unwrap(), b"one");
        assert_eq!(fs::read(&b.part).unwrap(), b"two");
        assert_eq!(names_in(b.film.parent().unwrap()), ["Film (2000).mkv"]);
    }

    #[test]
    fn a_file_that_does_not_say_its_length_is_not_joined() {
        let b = bench();
        let silent = |_: &Path| None;

        let result = append_part_with(&b.film, &b.part, &b.work, &silent, &glue);

        assert!(matches!(result, Err(JoinError::LengthUnknown(_))));
        assert_eq!(fs::read(&b.film).unwrap(), b"one");
    }

    /// The real thing, on two files that follow one another:
    /// `ROX_TEST_PARTS=/folder/with/part1.mkv+part2.mkv cargo test -p rox-core a_real_mkvmerge -- --ignored`
    #[test]
    #[ignore = "needs mkvmerge installed and ROX_TEST_PARTS naming a folder with part1.mkv and part2.mkv"]
    fn a_real_mkvmerge_joins_two_parts() {
        let parts = PathBuf::from(std::env::var_os("ROX_TEST_PARTS").expect("ROX_TEST_PARTS"));
        let dir = TempDir::new().unwrap();
        let film = dir.path().join("library/Film (2000).mkv");
        let work = dir.path().join("staging");
        let part = work.join("title_t00.mkv");
        fs::create_dir_all(film.parent().unwrap()).unwrap();
        fs::create_dir_all(&work).unwrap();
        fs::copy(parts.join("part1.mkv"), &film).unwrap();
        fs::copy(parts.join("part2.mkv"), &part).unwrap();
        let expected = length_secs(&film).unwrap() + length_secs(&part).unwrap();

        let joined = append_part(&find_mkvmerge().unwrap(), &film, &part, &work).unwrap();

        assert!(
            joined.abs_diff(expected) <= 1,
            "{joined} against {expected}"
        );
        assert_eq!(length_secs(&film), Some(joined));
        assert!(!part.exists());
        assert_eq!(names_in(film.parent().unwrap()), ["Film (2000).mkv"]);
        assert!(names_in(&work).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn mkvmerges_own_reason_is_reported() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let tool = dir.path().join("mkvmerge");
        fs::write(
            &tool,
            "#!/bin/sh\necho 'mkvmerge v1'\necho \"Error: The track parameters do not match.\"\nexit 2\n",
        )
        .unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();

        let result = run_mkvmerge(&tool, Path::new("o"), Path::new("a"), Path::new("b"));

        match result {
            Err(JoinError::Failed(reason)) => {
                assert_eq!(reason, "Error: The track parameters do not match.");
            }
            other => panic!("{other:?}"),
        }
    }
}
