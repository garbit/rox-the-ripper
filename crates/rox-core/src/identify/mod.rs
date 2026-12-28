//! Working out what a disc or file is.

pub mod dialogue;
pub mod discdb;
pub mod forgiving;
pub mod label;
pub mod movie;
pub mod opensubtitles;
#[cfg(test)]
pub(crate) mod testing;
pub mod tmdb;
pub mod tv;
pub mod tv_set;

pub use label::{LabelInfo, best_label, parse_label};
pub use movie::{MovieCandidate, MovieEvidence, MovieIdentification, identify_movie};
pub use tmdb::{
    Episode, Metadata, MetadataError, MovieDetails, MovieSummary, Season, SeasonSummary,
    SeriesDetails, SeriesSummary, Tmdb, TvMetadata,
};
pub use tv::{
    EpisodeAssignment, EpisodeFileEvidence, EpisodeTitle, ListedFit, NumberedTitle,
    SeriesCandidate, TvDoubt, TvEvidence, TvIdentification, WholeDisc, carries_on_from_library,
    check_numbering, identify_episode_file, identify_tv, identify_tv_with_long,
};
