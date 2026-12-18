//! Read a video file's own metadata without external tools.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// Extensions treated as video when scanning folders.
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "mpg", "mpeg", "ts", "m2ts", "wmv", "webm",
];

pub fn is_video_file(path: &Path) -> bool {
    extension_of(path).is_some_and(|ext| VIDEO_EXTENSIONS.contains(&ext.as_str()))
}

fn extension_of(path: &Path) -> Option<String> {
    Some(path.extension()?.to_str()?.to_lowercase())
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MediaInfo {
    /// Running time. `None` means the file does not say, which for an MKV
    /// usually means the rip was interrupted before it was finalized.
    pub duration_secs: Option<u32>,
    /// Title stored inside the file. MakeMKV writes the disc or title name here.
    pub title: Option<String>,
    pub chapters: u32,
    pub frame_rate: Option<f64>,
    pub audio_tracks: u32,
    pub subtitle_tracks: u32,
    /// The picture's size in pixels: 576 or 480 high for a DVD, 1080 for a
    /// Blu-ray.
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

impl MediaInfo {
    /// False for a file that looks cut short.
    pub fn is_complete(&self) -> bool {
        self.duration_secs.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProbeError {
    #[error("reading .{0} files is not supported yet")]
    Unsupported(String),
    #[error("the file is unreadable or incomplete: {0}")]
    Unreadable(String),
}

/// Read duration, title, chapter count and track counts from a video file.
pub fn probe(path: &Path) -> Result<MediaInfo, ProbeError> {
    match extension_of(path).as_deref() {
        Some("mkv" | "webm") => probe_matroska(path),
        Some("mp4" | "m4v" | "mov") => probe_mp4(path),
        Some(other) => Err(ProbeError::Unsupported(other.to_owned())),
        None => Err(ProbeError::Unsupported(String::new())),
    }
}

fn probe_matroska(path: &Path) -> Result<MediaInfo, ProbeError> {
    // The parser asserts on malformed input. A damaged file must become an
    // error here, not take the whole app down.
    let path = path.to_owned();
    let parsed = std::panic::catch_unwind(move || matroska::open(&path))
        .map_err(|_| ProbeError::Unreadable("the file structure is damaged".to_owned()))?
        .map_err(|e| ProbeError::Unreadable(e.to_string()))?;

    let count = |kind: matroska::Tracktype| -> u32 {
        parsed.tracks.iter().filter(|t| t.tracktype == kind).count() as u32
    };
    let frame_rate = parsed
        .tracks
        .iter()
        .filter(|t| t.tracktype == matroska::Tracktype::Video)
        .find_map(|t| t.default_duration)
        .map(|frame| 1.0 / frame.as_secs_f64())
        .filter(|rate| rate.is_finite() && *rate > 0.0)
        .map(|rate| (rate * 1000.0).round() / 1000.0);
    let picture = parsed.tracks.iter().find_map(|t| match &t.settings {
        matroska::Settings::Video(video) => Some((video.pixel_width, video.pixel_height)),
        _ => None,
    });

    Ok(MediaInfo {
        width: picture.map(|(width, _)| width as u32),
        height: picture.map(|(_, height)| height as u32),
        duration_secs: parsed
            .info
            .duration
            .map(|d| d.as_secs_f64().round() as u32)
            .filter(|secs| *secs > 0),
        title: parsed.info.title.filter(|t| !t.trim().is_empty()),
        chapters: parsed
            .chapters
            .iter()
            .map(|e| e.chapters.len() as u32)
            .sum(),
        frame_rate,
        audio_tracks: count(matroska::Tracktype::Audio),
        subtitle_tracks: count(matroska::Tracktype::Subtitle),
    })
}

fn probe_mp4(path: &Path) -> Result<MediaInfo, ProbeError> {
    use mp4::Metadata as _;

    // As with Matroska, a damaged file must be an error, never a crash.
    let path = path.to_owned();
    let parsed = std::panic::catch_unwind(move || -> Result<_, String> {
        let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        mp4::Mp4Reader::read_header(std::io::BufReader::new(file), size).map_err(|e| e.to_string())
    })
    .map_err(|_| ProbeError::Unreadable("the file structure is damaged".to_owned()))?
    .map_err(ProbeError::Unreadable)?;

    let count = |kind: mp4::TrackType| -> u32 {
        parsed
            .tracks()
            .values()
            .filter(|t| t.track_type().is_ok_and(|k| k == kind))
            .count() as u32
    };
    let frame_rate = parsed
        .tracks()
        .values()
        .filter(|t| t.track_type().is_ok_and(|k| k == mp4::TrackType::Video))
        .map(mp4::Mp4Track::frame_rate)
        .find(|rate| rate.is_finite() && *rate > 0.0)
        .map(|rate| (rate * 1000.0).round() / 1000.0);
    let picture = parsed
        .tracks()
        .values()
        .find(|t| t.track_type().is_ok_and(|k| k == mp4::TrackType::Video))
        .map(|t| (u32::from(t.width()), u32::from(t.height())));

    Ok(MediaInfo {
        width: picture.map(|(width, _)| width),
        height: picture.map(|(_, height)| height),
        duration_secs: Some(parsed.duration().as_secs_f64().round() as u32)
            .filter(|secs| *secs > 0),
        title: parsed
            .metadata()
            .title()
            .map(|t| t.into_owned())
            .filter(|t| !t.trim().is_empty()),
        // MP4 chapter lists are not read.
        chapters: 0,
        frame_rate,
        audio_tracks: count(mp4::TrackType::Audio),
        subtitle_tracks: count(mp4::TrackType::Subtitle),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// Tiny files made with ffmpeg: a 3-second clip with a title and two
    /// chapters, the same stream cut off mid-write, and a text file.
    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/media")
            .join(name)
    }

    #[test]
    fn reads_a_complete_mkv() {
        let info = probe(&fixture("tiny.mkv")).unwrap();
        assert_eq!(info.duration_secs, Some(3));
        assert_eq!(info.title.as_deref(), Some("Test Title"));
        assert_eq!(info.chapters, 2);
        assert_eq!(info.frame_rate, Some(25.0));
        assert_eq!(info.audio_tracks, 0);
        assert_eq!((info.width, info.height), (Some(64), Some(48)));
        assert!(info.is_complete());
    }

    #[test]
    fn truncated_mkv_is_not_complete() {
        match probe(&fixture("truncated.mkv")) {
            Ok(info) => assert!(!info.is_complete(), "{info:?}"),
            Err(ProbeError::Unreadable(_)) => {}
            Err(other) => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn garbage_and_missing_files_are_errors_not_panics() {
        assert!(matches!(
            probe(&fixture("garbage.mkv")),
            Err(ProbeError::Unreadable(_))
        ));
        assert!(matches!(
            probe(&fixture("does-not-exist.mkv")),
            Err(ProbeError::Unreadable(_))
        ));
    }

    #[test]
    fn reads_a_complete_mp4() {
        let info = probe(&fixture("tiny.mp4")).unwrap();
        assert_eq!(info.duration_secs, Some(4));
        assert_eq!(info.title.as_deref(), Some("Test Film"));
        assert_eq!(info.frame_rate, Some(25.0));
        assert_eq!(info.audio_tracks, 1);
        assert_eq!((info.width, info.height), (Some(64), Some(48)));
        assert!(info.is_complete());
        // The same reader serves the other MP4-family extensions.
        assert_eq!(extension_of(Path::new("a.M4V")).as_deref(), Some("m4v"));
    }

    #[test]
    fn truncated_mp4_is_an_error_not_a_panic() {
        match probe(&fixture("truncated.mp4")) {
            Ok(info) => assert!(!info.is_complete(), "{info:?}"),
            Err(ProbeError::Unreadable(_)) => {}
            Err(other) => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn other_formats_are_reported_as_unsupported() {
        assert_eq!(
            probe(Path::new("film.avi")),
            Err(ProbeError::Unsupported("avi".into()))
        );
        assert_eq!(
            probe(Path::new("no-extension")),
            Err(ProbeError::Unsupported(String::new()))
        );
    }

    #[test]
    fn recognises_video_extensions() {
        assert!(is_video_file(Path::new("a/b/Film.MKV")));
        assert!(is_video_file(Path::new("film.mp4")));
        assert!(!is_video_file(Path::new("notes.txt")));
        assert!(!is_video_file(Path::new("mkv")));
    }
}
