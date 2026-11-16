//! Filing finished files into a Jellyfin library.

pub mod mover;
pub mod naming;

pub use mover::{
    LIBRARY_MARKER, MoveError, MoveOutcome, check_library_root, mark_library_root,
    move_into_library,
};
pub use naming::{MovieName, SeriesName, sanitize_component};
