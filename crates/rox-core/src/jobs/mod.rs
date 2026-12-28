//! The running app: a loop that watches the drive and takes each disc through
//! scan, identify, rip and eject, plus a queue that files finished rips into
//! the library. It has no user interface; one connects with
//! [`Engine::subscribe`] and sends commands through the other methods.

pub mod engine;
pub mod from_discdb;
pub mod model;
pub mod pipeline;
pub mod preflight;
pub mod store;

pub use engine::{
    AppPaths, CommandError, Engine, EpisodeAnswer, FiledEpisode, Host, IfFiled, LibrariesReached,
    LookedUpAgain, Options, ShowsSuggestion, SystemHost, Watched,
};
pub use from_discdb::{DiscDbFinding, DiscDbSkip, RecordSummary};
pub use model::{
    Activity, Blocker, CopyFacts, DiscItem, DiscItemKind, DiscItemState, DriveInfo, DriveStatus,
    Event, IfFilmFiled, InTheWay, Job, JobKind, JobState, JoinOffer, MovieChoice, Notice,
    NoticeKind, OnTheBox, Progress, ReviewReason, RippedTitle, Snapshot, Stage, Status,
};
pub use preflight::{
    BLURAY_RIP_BYTES, Check, CheckId, CheckStatus, DVD_RIP_BYTES, Preflight, Room,
    ignore_dvd_autoplay, preflight,
};
