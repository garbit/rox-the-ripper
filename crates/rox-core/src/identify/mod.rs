//! Working out what a disc or file is.

pub mod label;
pub mod movie;
#[cfg(test)]
pub(crate) mod testing;
pub mod tmdb;

pub use label::{LabelInfo, best_label, parse_label};
pub use movie::{MovieCandidate, MovieEvidence, MovieIdentification, identify_movie};
pub use tmdb::{Metadata, MetadataError, MovieDetails, MovieSummary, Tmdb};
