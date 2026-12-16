//! Reading facts from video files.

pub mod probe;

pub use probe::{MediaInfo, ProbeError, VIDEO_EXTENSIONS, is_video_file, probe};

pub mod read_text;
pub mod subtitles;
