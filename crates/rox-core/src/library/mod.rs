//! Filing finished files into a Jellyfin or Plex library.

pub mod catalogue;
pub mod join;
pub mod journal;
pub mod mover;
pub mod naming;
pub mod refile;
pub mod shows;

pub use journal::{Journal, JournalEntry, UndoOutcome};
pub use mover::{
    Halt, LIBRARY_MARKER, MoveError, MoveOutcome, check_library_root, mark_library_root,
    move_into_library, move_into_library_unless, move_into_library_via, move_without_replacing,
    partial_copy, partial_copy_for, same_file,
};
pub use naming::{ExtraKind, MediaServer, MovieName, SeriesName, sanitize_component};
pub use shows::{
    EpisodeCode, already_filed, filed_episodes, find_episode_code, last_filed_episode,
    series_folder,
};
