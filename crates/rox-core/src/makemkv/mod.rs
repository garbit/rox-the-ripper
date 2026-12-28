//! Everything that talks to MakeMKV's command-line tool.

pub mod attr;
pub mod codes;
pub mod config_file;
pub mod install;
pub mod model;
#[cfg(test)]
mod real_output_tests;
pub mod robot;
pub mod runner;
pub mod selection;

pub use model::{DiscScan, Drive, DriveState, Message, Stream, Title, clips_of};
pub use runner::{
    DEFAULT_MIN_LENGTH_SECS, Error, MakeMkv, NO_PROGRESS, ProgressEvent, RipSummary, Source,
    TitleSelection, with_detail,
};
pub use selection::{AudioPolicy, SelectionContext, SubtitlePolicy, TrackPolicy, selection_rule};
