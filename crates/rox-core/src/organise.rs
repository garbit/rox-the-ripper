//! Plan how to file a folder of earlier rips into the library.
//!
//! Planning only reads. It produces one proposal per file found, which a
//! person reviews before anything is moved.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::classify::{DiscKind, DropReason, TitleFacts, classify};
use crate::identify::{
    EpisodeFileEvidence, EpisodeTitle, LabelInfo, Metadata, MetadataError, MovieCandidate,
    MovieEvidence, MovieSummary, SeriesSummary, TvDoubt, TvEvidence, TvIdentification, TvMetadata,
    identify_episode_file, identify_movie, identify_tv_with_long, parse_label,
};
use crate::jobs::MovieChoice;
use crate::library::{
    Journal, JournalEntry, MediaServer, MoveError, MoveOutcome, MovieName, SeriesName, UndoOutcome,
    already_filed, find_episode_code, last_filed_episode, move_into_library, sanitize_component,
};
use crate::settings::Settings;
use crate::source::{FolderItem, FolderScan, MediaFile};

const MIN_FEATURE_SECS: u32 = 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    /// Matched with confidence; moved when the plan is applied.
    Ready,
    /// A best guess exists, but a person needs to confirm or choose.
    NeedsChoice,
    /// Nothing usable was found.
    Unmatched,
    /// The destination already holds a file.
    Conflict,
    /// Bonus material, a duplicate or a play-all title. Left in place.
    Skipped,
    /// Already in Jellyfin's layout. Left alone.
    Organised,
    /// Cannot be read. Never moved.
    Unreadable,
}

/// The series, season and episode a file was matched to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TvMatch {
    pub series: Option<SeriesSummary>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    /// Set when the file holds several consecutive episodes.
    pub last_episode: Option<u32>,
    /// Why the match needs a person; empty when it does not.
    pub doubts: Vec<TvDoubt>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Proposal {
    pub source: PathBuf,
    /// Where the file would go. For `NeedsChoice` this is the best guess.
    pub target: Option<PathBuf>,
    pub status: ProposalStatus,
    /// Film candidates, best first.
    pub candidates: Vec<MovieCandidate>,
    /// Set for TV episodes.
    pub tv: Option<TvMatch>,
    pub note: Option<String>,
}

impl Proposal {
    fn plain(source: &Path, status: ProposalStatus, note: impl Into<String>) -> Self {
        Self {
            source: source.to_owned(),
            target: None,
            status,
            candidates: Vec::new(),
            tv: None,
            note: Some(note.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OrganisePlan {
    pub root: PathBuf,
    pub proposals: Vec<Proposal>,
}

impl OrganisePlan {
    pub fn count(&self, status: ProposalStatus) -> usize {
        self.proposals.iter().filter(|p| p.status == status).count()
    }
}

/// The library folders files would be filed into.
#[derive(Debug, Clone, Copy)]
pub struct Libraries<'a> {
    pub movies: &'a Path,
    pub shows: &'a Path,
    /// The media server whose naming the targets follow.
    pub server: MediaServer,
}

/// Shared state while planning one folder.
struct Planner<'a, M> {
    meta: &'a M,
    libraries: Libraries<'a>,
    /// Last episode this plan would file, per series and season. Lets the
    /// folder for disc 2 carry on from the folder for disc 1 when neither is
    /// in the library yet.
    planned: Mutex<HashMap<(u64, u32), u32>>,
}

/// Build a plan for everything in `scan`.
pub async fn plan_folder(
    scan: &FolderScan,
    meta: &(impl Metadata + TvMetadata),
    libraries: Libraries<'_>,
) -> Result<OrganisePlan, MetadataError> {
    let plan = plan_folder_with(scan, meta, libraries, &|_, _, _| true).await?;
    Ok(plan.expect("never asked to stop"))
}

/// [`plan_folder`], saying before each file or disc folder is looked up how
/// many are done, of how many, and which is next. `each` returns whether to
/// carry on: `Ok(None)` when it said to stop.
pub async fn plan_folder_with(
    scan: &FolderScan,
    meta: &(impl Metadata + TvMetadata),
    libraries: Libraries<'_>,
    each: &(dyn Fn(usize, usize, &Path) -> bool + Sync),
) -> Result<Option<OrganisePlan>, MetadataError> {
    let planner = Planner {
        meta,
        libraries,
        planned: Mutex::new(HashMap::new()),
    };
    let mut proposals = Vec::new();
    // Folders arrive in name order, so disc 1 of a season is planned before disc 2.
    for (done, item) in scan.items.iter().enumerate() {
        let next = match item {
            FolderItem::Organised { path }
            | FolderItem::Unreadable { path, .. }
            | FolderItem::Disc { path, .. } => path,
            FolderItem::Loose { file } => &file.path,
        };
        if !each(done, scan.items.len(), next) {
            return Ok(None);
        }
        match item {
            FolderItem::Organised { path } => proposals.push(Proposal {
                source: path.clone(),
                target: None,
                status: ProposalStatus::Organised,
                candidates: Vec::new(),
                tv: None,
                note: None,
            }),
            FolderItem::Unreadable { path, reason } => {
                proposals.push(Proposal::plain(path, ProposalStatus::Unreadable, reason));
            }
            FolderItem::Loose { file } => proposals.push(planner.loose(file).await?),
            FolderItem::Disc { path, files } => {
                proposals.extend(planner.disc(path, files).await?);
            }
        }
    }
    proposals.sort_by(|a, b| a.source.cmp(&b.source));
    Ok(Some(OrganisePlan {
        root: scan.root.clone(),
        proposals,
    }))
}

impl<M: Metadata + TvMetadata> Planner<'_, M> {
    async fn loose(&self, file: &MediaFile) -> Result<Proposal, MetadataError> {
        let stem = stem_of(&file.path);
        if let Some(code) = find_episode_code(&stem) {
            let label = parse_label(&stem[..code.start]);
            let identification = identify_episode_file(
                self.meta,
                &EpisodeFileEvidence {
                    label: &label,
                    season: code.season,
                    episode: code.episode,
                    last_episode: code.last_episode,
                    duration_secs: duration_of(file),
                    frame_rate: frame_rate_of(file),
                },
            )
            .await?;
            return Ok(self
                .episodes(std::slice::from_ref(file), &[0], &label, &identification)
                .remove(0));
        }
        if let Some(secs) = duration_of(file)
            && secs < MIN_FEATURE_SECS
        {
            return Ok(Proposal::plain(
                &file.path,
                ProposalStatus::Unmatched,
                format!(
                    "{} minutes long: too short to be a film, and the name gives no episode number",
                    secs / 60
                ),
            ));
        }
        self.movie(file, parse_label(&stem)).await
    }

    async fn disc(
        &self,
        folder: &Path,
        files: &[MediaFile],
    ) -> Result<Vec<Proposal>, MetadataError> {
        let facts: Vec<TitleFacts> = files
            .iter()
            .enumerate()
            .filter_map(|(index, file)| {
                Some(TitleFacts {
                    id: index as u32,
                    duration_secs: duration_of(file)?,
                    size_bytes: Some(file.size_bytes),
                    // Earlier rips carry no segment map, so duplicates and
                    // play-all titles are judged on length and size alone.
                    segments_map: None,
                    clips: None,
                    order: file.title_index.unwrap_or(index as u32),
                })
            })
            .collect();
        let classification = classify(&facts);
        let file = |id: u32| &files[id as usize];

        let mut proposals = Vec::new();
        for (id, reason) in &classification.dropped {
            let note = match reason {
                DropReason::Duplicate => "same content as another title in this folder",
                DropReason::PlayAll => "a \"play all\" title: the other titles joined together",
                DropReason::Extra => "bonus material; left in place",
            };
            proposals.push(Proposal::plain(
                &file(*id).path,
                ProposalStatus::Skipped,
                note,
            ));
        }

        match &classification.kind {
            DiscKind::Movie { main, alternates } => {
                let main_file = file(*main);
                let mut proposal = self
                    .movie(main_file, folder_label(folder, main_file))
                    .await?;
                if !alternates.is_empty() {
                    if proposal.status == ProposalStatus::Ready {
                        proposal.status = ProposalStatus::NeedsChoice;
                    }
                    proposal.note = Some(format!(
                        "this folder holds {} feature-length titles, usually two cuts of the film: say yes to the one to file; the others stay where they are",
                        alternates.len() + 1
                    ));
                    for id in alternates {
                        proposals.push(Proposal::plain(
                            &file(*id).path,
                            ProposalStatus::NeedsChoice,
                            "another feature-length title from the same disc; it stays where it is unless you say what it is",
                        ));
                    }
                }
                proposals.push(proposal);
            }
            DiscKind::Tv {
                episodes,
                doubles,
                long,
            } => {
                let label = folder_label(folder, file(episodes[0]));
                let titles: Vec<EpisodeTitle> = episodes
                    .iter()
                    .map(|id| EpisodeTitle {
                        id: *id,
                        duration_secs: duration_of(file(*id)).unwrap_or(0),
                        double: doubles.contains(id),
                    })
                    .collect();
                let (identification, long_are_extras) = identify_tv_with_long(
                    self.meta,
                    &TvEvidence {
                        label: &label,
                        titles: &titles,
                        frame_rate: frame_rate_of(file(episodes[0])),
                        last_filed: &|series, season| self.last_filed(series, season),
                        // Loose files keep no record of the discs they
                        // came from.
                        filed_whole: None,
                    },
                    long,
                )
                .await?;
                let mut episodes = episodes.clone();
                if long_are_extras {
                    episodes.retain(|id| !long.contains(id));
                    for id in long {
                        proposals.push(Proposal::plain(
                            &file(*id).path,
                            ProposalStatus::Skipped,
                            "bonus material; left in place",
                        ));
                    }
                }
                proposals.extend(self.episodes(files, &episodes, &label, &identification));
            }
            DiscKind::Unknown => {
                let listed: Vec<u32> = classification.dropped.iter().map(|(id, _)| *id).collect();
                for (index, file) in files.iter().enumerate() {
                    if !listed.contains(&(index as u32)) {
                        proposals.push(Proposal::plain(
                            &file.path,
                            ProposalStatus::Unmatched,
                            "could not tell whether this folder is a film or a set of episodes",
                        ));
                    }
                }
            }
        }
        Ok(proposals)
    }

    /// The last episode filed for a series and season, counting both the
    /// library and what this plan has already proposed.
    fn last_filed(&self, series: u64, season: u32) -> Option<u32> {
        let planned = self
            .planned
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(series, season))
            .copied();
        planned.max(last_filed_episode(self.libraries.shows, series, season))
    }

    /// Turn a TV identification into one proposal per episode file.
    /// `ids[i]` is the index in `files` of the i-th assignment's file.
    fn episodes(
        &self,
        files: &[MediaFile],
        ids: &[u32],
        label: &LabelInfo,
        identification: &TvIdentification,
    ) -> Vec<Proposal> {
        let series = identification.series();
        let confident = identification.confident();
        let note = (!identification.doubts.is_empty()).then(|| {
            identification
                .doubts
                .iter()
                .map(|doubt| explain(*doubt, label))
                .collect::<Vec<_>>()
                .join("; ")
        });

        let mut proposals = Vec::with_capacity(ids.len());
        for (position, id) in ids.iter().enumerate() {
            let file = &files[*id as usize];
            let assignment = identification.assignments.get(position);
            let target = match (series, identification.season, assignment) {
                (Some(series), Some(season), Some(assignment)) => Some(
                    SeriesName {
                        title: &series.name,
                        year: series.year,
                        tmdb_id: series.id,
                        server: self.libraries.server,
                    }
                    .episode_path(
                        self.libraries.shows,
                        season,
                        assignment.episode,
                        assignment.last_episode,
                        assignment.episode_name.as_deref(),
                        extension_of(&file.path),
                    ),
                ),
                _ => None,
            };
            let (status, note) = match &target {
                None => (ProposalStatus::Unmatched, note.clone()),
                Some(_) if !confident => (ProposalStatus::NeedsChoice, note.clone()),
                Some(target) if already_filed(target).is_some() => (
                    ProposalStatus::Conflict,
                    Some("a file is already at the destination".to_owned()),
                ),
                Some(_) => (ProposalStatus::Ready, None),
            };
            proposals.push(Proposal {
                source: file.path.clone(),
                target,
                status,
                candidates: Vec::new(),
                tv: Some(TvMatch {
                    series: series.cloned(),
                    season: identification.season,
                    episode: assignment.map(|a| a.episode),
                    last_episode: assignment.and_then(|a| a.last_episode),
                    doubts: identification.doubts.clone(),
                }),
                note,
            });
        }

        // Only a mapping that will be filed as it stands moves the season on
        // for the next folder.
        if confident
            && let (Some(series), Some(season), Some(last)) = (
                series,
                identification.season,
                identification.assignments.last(),
            )
        {
            let end = last.last_episode.unwrap_or(last.episode);
            let mut planned = self
                .planned
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let entry = planned.entry((series.id, season)).or_insert(end);
            *entry = (*entry).max(end);
        }
        proposals
    }

    async fn movie(&self, file: &MediaFile, label: LabelInfo) -> Result<Proposal, MetadataError> {
        let evidence = MovieEvidence {
            label: &label,
            duration_secs: duration_of(file),
            frame_rate: frame_rate_of(file),
        };
        let identification = identify_movie(self.meta, &evidence).await?;

        let Some(best) = identification.best() else {
            let note = if label.generic {
                "the name says nothing about the content".to_owned()
            } else {
                format!("no film found for \"{}\"", label.query)
            };
            return Ok(Proposal::plain(&file.path, ProposalStatus::Unmatched, note));
        };

        let target = MovieName {
            title: &best.movie.title,
            year: best.movie.year,
            tmdb_id: best.movie.id,
            server: self.libraries.server,
        }
        .file_path(self.libraries.movies, None, extension_of(&file.path));

        let (status, note) = if !identification.confident {
            (
                ProposalStatus::NeedsChoice,
                Some("not certain enough to file without a check".to_owned()),
            )
        } else if target.exists() {
            (
                ProposalStatus::Conflict,
                Some("a file is already at the destination".to_owned()),
            )
        } else {
            (ProposalStatus::Ready, None)
        };

        Ok(Proposal {
            source: file.path.clone(),
            target: Some(target),
            status,
            candidates: identification.candidates,
            tv: None,
            note,
        })
    }
}

/// A person's own answer for one file of a plan, in place of what the
/// planner worked out.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Correction {
    /// File it as this film.
    Film { choice: MovieChoice },
    /// File it as this episode of a series, or as a run of episodes ending
    /// at `last_episode`.
    Episode {
        series_id: u64,
        season: u32,
        episode: u32,
        #[serde(default)]
        last_episode: Option<u32>,
    },
    /// Keep the destination folder but give the file this name. The
    /// file's own extension is kept.
    Rename { name: String },
    /// Leave the file where it is.
    Leave,
}

/// Why a correction could not be made.
#[derive(Debug, thiserror::Error)]
pub enum CorrectionError {
    #[error("that file is not in this preview; read the folder again")]
    NotInPlan,
    #[error("this file cannot be read, so it is never moved")]
    Unreadable,
    #[error("choose what the file is before renaming it")]
    NothingToRename,
    #[error("type a name for the file")]
    EmptyName,
    #[error("season {0} has no episode {1} on TMDB")]
    NoSuchEpisode(u32, u32),
    #[error(transparent)]
    Metadata(#[from] MetadataError),
}

/// Apply a person's `correction` to the proposal for `source`, and return
/// the proposal as it now stands. A file given an answer is ready to file,
/// unless something is already at its destination or another file of this
/// plan is going there.
pub async fn correct(
    plan: &mut OrganisePlan,
    source: &Path,
    correction: Correction,
    meta: &impl TvMetadata,
    libraries: Libraries<'_>,
) -> Result<Proposal, CorrectionError> {
    let index = plan
        .proposals
        .iter()
        .position(|p| p.source == source)
        .ok_or(CorrectionError::NotInPlan)?;
    let current = &plan.proposals[index];
    if current.status == ProposalStatus::Unreadable {
        return Err(CorrectionError::Unreadable);
    }
    let extension = extension_of(source);
    let mut next = current.clone();
    next.note = None;

    match correction {
        Correction::Leave => {
            next.status = ProposalStatus::Skipped;
            next.target = None;
            next.note = Some("you chose to leave this where it is".to_owned());
            plan.proposals[index] = next.clone();
            return Ok(next);
        }
        Correction::Film { choice } => {
            next.target = Some(
                MovieName {
                    title: &choice.title,
                    year: choice.year,
                    tmdb_id: choice.tmdb_id,
                    server: libraries.server,
                }
                .file_path(libraries.movies, None, extension),
            );
            // Keep what the planner knew about this film (its running time)
            // when it was among the suggestions.
            let known = next
                .candidates
                .iter()
                .position(|c| c.movie.id == choice.tmdb_id);
            let chosen = match known {
                Some(at) => next.candidates.remove(at),
                None => MovieCandidate {
                    movie: MovieSummary {
                        id: choice.tmdb_id,
                        title: choice.title.clone(),
                        original_title: None,
                        original_language: None,
                        year: choice.year,
                        popularity: 0.0,
                        vote_count: 0,
                        poster_path: choice.poster_path.clone(),
                        overview: None,
                    },
                    runtime_mins: None,
                    score: 1.0,
                    title_score: 1.0,
                    runtime_delta_mins: None,
                },
            };
            next.candidates.insert(0, chosen);
            next.tv = None;
        }
        Correction::Episode {
            series_id,
            season,
            episode,
            last_episode,
        } => {
            let series = meta.series(series_id).await?.summary();
            let listed = meta.season(series_id, season).await?;
            let Some(first) = listed.episodes.iter().find(|e| e.number == episode) else {
                return Err(CorrectionError::NoSuchEpisode(season, episode));
            };
            let last_episode = last_episode.filter(|last| *last > episode);
            if let Some(last) = last_episode
                && !listed.episodes.iter().any(|e| e.number == last)
            {
                return Err(CorrectionError::NoSuchEpisode(season, last));
            }
            // A run of episodes is named by its first only when it has one name.
            let name = if last_episode.is_none() {
                first.name.as_deref()
            } else {
                None
            };
            next.target = Some(
                SeriesName {
                    title: &series.name,
                    year: series.year,
                    tmdb_id: series.id,
                    server: libraries.server,
                }
                .episode_path(
                    libraries.shows,
                    season,
                    episode,
                    last_episode,
                    name,
                    extension,
                ),
            );
            next.tv = Some(TvMatch {
                series: Some(series),
                season: Some(season),
                episode: Some(episode),
                last_episode,
                doubts: Vec::new(),
            });
            next.candidates.clear();
        }
        Correction::Rename { name } => {
            let Some(target) = &next.target else {
                return Err(CorrectionError::NothingToRename);
            };
            let typed = name.trim();
            let typed = typed
                .strip_suffix(&format!(".{extension}"))
                .unwrap_or(typed)
                .trim();
            if typed.trim_matches(['.', ' ']).is_empty() {
                return Err(CorrectionError::EmptyName);
            }
            let clean = sanitize_component(typed);
            let file = if extension.is_empty() {
                clean
            } else {
                format!("{clean}.{extension}")
            };
            next.target = Some(target.with_file_name(file));
        }
    }

    let target = next
        .target
        .clone()
        .expect("every answer above sets a target");
    let taken_here = plan.proposals.iter().enumerate().any(|(at, other)| {
        at != index
            && other.status == ProposalStatus::Ready
            && other.target.as_ref() == Some(&target)
    });
    let in_library = if next.tv.is_some() {
        already_filed(&target).is_some()
    } else {
        target.exists()
    };
    (next.status, next.note) = if in_library {
        (
            ProposalStatus::Conflict,
            Some("a file is already at the destination".to_owned()),
        )
    } else if taken_here {
        (
            ProposalStatus::Conflict,
            // The Organise screen knows this clash by these words (CLASH_HERE).
            Some("another file in this folder is already going there".to_owned()),
        )
    } else {
        (ProposalStatus::Ready, None)
    };
    plan.proposals[index] = next.clone();
    Ok(next)
}

/// What happened to one proposal when the plan was applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "result")]
pub enum Applied {
    Moved,
    /// An identical file was already in the library. The source was left
    /// where it is.
    AlreadyInLibrary,
    Failed {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppliedFile {
    pub source: PathBuf,
    pub target: PathBuf,
    pub result: Applied,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApplyReport {
    /// The undo journal, if anything was moved.
    pub journal: Option<PathBuf>,
    pub files: Vec<AppliedFile>,
}

/// Carry out a plan: move every `Ready` proposal into the library.
///
/// Nothing else is touched. Each move is recorded in a journal under
/// `journal_dir` as it happens, so [`undo_last`] can put the files back.
/// `on_progress(source, done, total)` reports bytes during cross-volume copies.
pub fn apply_plan(
    plan: &OrganisePlan,
    libraries: Libraries<'_>,
    journal_dir: &Path,
    on_progress: &mut dyn FnMut(&Path, u64, u64),
) -> io::Result<ApplyReport> {
    let mut journal = Journal::new(&plan.root);
    // Prove the journal can be written before moving anything.
    let journal_path = journal.save(journal_dir)?;
    let mut files = Vec::new();

    for proposal in &plan.proposals {
        let (ProposalStatus::Ready, Some(target)) = (proposal.status, &proposal.target) else {
            continue;
        };
        let source = &proposal.source;
        let root = [libraries.movies, libraries.shows]
            .into_iter()
            .find(|root| target.starts_with(root));
        let size_bytes = source.metadata().map(|m| m.len()).unwrap_or(0);

        let result = match root {
            None => Applied::Failed {
                reason: "the destination is not inside a library folder".to_owned(),
            },
            Some(root) => {
                match move_into_library(source, root, target, &mut |done, total| {
                    on_progress(source, done, total);
                }) {
                    Ok(MoveOutcome::Renamed | MoveOutcome::Copied) => {
                        journal.entries.push(JournalEntry {
                            from: source.clone(),
                            to: target.clone(),
                            size_bytes,
                        });
                        journal.save(journal_dir)?;
                        Applied::Moved
                    }
                    Ok(MoveOutcome::AlreadyThere) => Applied::AlreadyInLibrary,
                    Err(MoveError::Io(e)) => Applied::Failed {
                        reason: e.to_string(),
                    },
                    Err(other) => Applied::Failed {
                        reason: other.to_string(),
                    },
                }
            }
        };
        files.push(AppliedFile {
            source: source.clone(),
            target: target.clone(),
            result,
        });
    }

    // Tidy up folders the moves left empty. `remove_dir` refuses a folder
    // with anything in it, and the scanned folder itself is always kept.
    for file in files.iter().filter(|f| f.result == Applied::Moved) {
        if let Some(parent) = file.source.parent()
            && parent != plan.root
            && parent.starts_with(&plan.root)
        {
            remove_if_emptied(parent);
        }
    }

    let journal = if journal.entries.is_empty() {
        let _ = std::fs::remove_file(&journal_path);
        None
    } else {
        Some(journal_path)
    };
    Ok(ApplyReport { journal, files })
}

/// Files the operating system scatters into folders, which do not make a
/// folder "in use".
const CLUTTER: &[&str] = &[".DS_Store", "Thumbs.db", "desktop.ini"];

/// Remove `dir` if nothing is left in it but operating-system clutter.
/// A folder with any real file or subfolder is left exactly as it is.
fn remove_if_emptied(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let entries: Vec<_> = entries.flatten().collect();
    let only_clutter = entries.iter().all(|entry| {
        entry.file_type().is_ok_and(|t| t.is_file())
            && entry
                .file_name()
                .to_str()
                .is_some_and(|name| CLUTTER.contains(&name))
    });
    if !only_clutter {
        return;
    }
    for entry in entries {
        let _ = std::fs::remove_file(entry.path());
    }
    let _ = std::fs::remove_dir(dir);
}

/// Undo the most recent organise that has not been undone. Returns `None`
/// when there is nothing to undo.
///
/// Files that are no longer exactly as they were filed are skipped and
/// reported. The journal stays available for another try until every file is
/// either back or gone.
pub fn undo_last(journal_dir: &Path) -> io::Result<Option<Vec<(JournalEntry, UndoOutcome)>>> {
    let Some(mut journal) = Journal::latest(journal_dir)? else {
        return Ok(None);
    };
    let results = journal.undo();
    let finished = results
        .iter()
        .all(|(_, outcome)| matches!(outcome, UndoOutcome::Restored | UndoOutcome::Missing));
    if finished {
        journal.undone = true;
        journal.save(journal_dir)?;
    }
    Ok(Some(results))
}

/// Undo the most recent organise, as [`undo_last`] does, and when any file
/// went back ask the media servers in `settings` to look again, as after an
/// organise: what they show has changed. They are asked in the background,
/// which needs a Tokio runtime (a blocking task of one will do).
pub fn undo_last_and_refresh(
    journal_dir: &Path,
    settings: &Settings,
) -> io::Result<Option<Vec<(JournalEntry, UndoOutcome)>>> {
    let results = undo_last(journal_dir)?;
    let restored = results
        .iter()
        .flatten()
        .any(|(_, outcome)| *outcome == UndoOutcome::Restored);
    if restored {
        crate::outbound::refresh_media_servers_soon(settings);
    }
    Ok(results)
}

/// A doubt about a TV match, in plain words.
fn explain(doubt: TvDoubt, label: &LabelInfo) -> String {
    match doubt {
        TvDoubt::NoSeries if label.generic => "the name says nothing about the content".to_owned(),
        TvDoubt::NoSeries => format!("no series found for \"{}\"", label.query),
        TvDoubt::SeriesUnclear => "more than one series fits this name".to_owned(),
        TvDoubt::SeasonUnknown => "the name does not say which season this is".to_owned(),
        TvDoubt::StartUnknown => {
            "not the first disc, and the earlier episodes of this season are not in the library"
                .to_owned()
        }
        TvDoubt::PastEndOfSeason => "the season does not have that many episodes".to_owned(),
        TvDoubt::RuntimeMismatch => "the length does not fit the episode".to_owned(),
        TvDoubt::RuntimesUnknown => {
            "no running times are listed to check the episode order against".to_owned()
        }
    }
}

/// Label for a disc folder: its name, or the title stored in the main file
/// when the folder name says nothing (`DVD_VIDEO`).
fn folder_label(folder: &Path, main_file: &MediaFile) -> LabelInfo {
    let from_folder = parse_label(&name_of(folder));
    if !from_folder.generic {
        return from_folder;
    }
    main_file
        .info
        .as_ref()
        .and_then(|info| info.title.as_deref())
        .map(parse_label)
        .filter(|label| !label.generic)
        .unwrap_or(from_folder)
}

fn duration_of(file: &MediaFile) -> Option<u32> {
    file.info.as_ref()?.duration_secs
}

fn frame_rate_of(file: &MediaFile) -> Option<f64> {
    file.info.as_ref()?.frame_rate
}

fn extension_of(path: &Path) -> &str {
    path.extension().and_then(|e| e.to_str()).unwrap_or("mkv")
}

fn stem_of(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::identify::testing::{Broken, Fake, FakeBoth, FakeTv};
    use crate::media::MediaInfo;

    const ROOT: &str = "/rips";
    const MOVIES: &str = "/library/Movies";
    const SHOWS: &str = "/library/Shows";

    fn libraries() -> Libraries<'static> {
        Libraries {
            movies: Path::new(MOVIES),
            shows: Path::new(SHOWS),
            server: MediaServer::Jellyfin,
        }
    }

    /// Friends: two seasons of 22-minute episodes. The id is made up.
    fn shows() -> FakeTv {
        FakeTv::default()
            .series(100, "Friends", 1994)
            .season(100, 1, &[Some(22); 24])
            .season(100, 2, &[Some(22); 24])
    }

    fn meta() -> FakeBoth {
        FakeBoth {
            films: films(),
            tv: shows(),
        }
    }

    fn media(path: &str, minutes: f64, title_index: Option<u32>) -> MediaFile {
        MediaFile {
            path: PathBuf::from(ROOT).join(path),
            size_bytes: (minutes * 45_000_000.0) as u64
                + title_index.unwrap_or(0) as u64 * 77_000_000,
            info: Some(MediaInfo {
                duration_secs: Some((minutes * 60.0) as u32),
                frame_rate: Some(25.0),
                ..MediaInfo::default()
            }),
            title_index,
        }
    }

    fn disc(folder: &str, minutes: &[f64]) -> FolderItem {
        FolderItem::Disc {
            path: PathBuf::from(ROOT).join(folder),
            files: minutes
                .iter()
                .enumerate()
                .map(|(i, m)| media(&format!("{folder}/title_t{i:02}.mkv"), *m, Some(i as u32)))
                .collect(),
        }
    }

    fn scan(items: Vec<FolderItem>) -> FolderScan {
        FolderScan {
            root: ROOT.into(),
            items,
        }
    }

    fn films() -> Fake {
        Fake::new(&[
            (634, "Bridget Jones's Diary", 2001, Some(97)),
            (9001, "Bridget Jones: The Edge of Reason", 2004, Some(108)),
            (9100, "The Thing", 1982, Some(109)),
            (9101, "The Thing", 2011, Some(103)),
        ])
    }

    async fn plan(items: Vec<FolderItem>) -> OrganisePlan {
        plan_folder(&scan(items), &meta(), libraries())
            .await
            .unwrap()
    }

    fn find<'a>(plan: &'a OrganisePlan, source: &str) -> &'a Proposal {
        let source = PathBuf::from(ROOT).join(source);
        plan.proposals
            .iter()
            .find(|p| p.source == source)
            .unwrap_or_else(|| panic!("no proposal for {}", source.display()))
    }

    #[tokio::test]
    async fn makemkv_folder_with_film_and_extras() {
        // 97 min at PAL speed, plus two short extras.
        let plan = plan(vec![disc("BRIDGET_JONES_DIARY", &[93.1, 12.0, 4.0])]).await;

        let film = find(&plan, "BRIDGET_JONES_DIARY/title_t00.mkv");
        assert_eq!(film.status, ProposalStatus::Ready);
        assert_eq!(
            film.target.as_deref(),
            Some(Path::new(
                "/library/Movies/Bridget Jones's Diary (2001) [tmdbid-634]/Bridget Jones's Diary (2001) [tmdbid-634].mkv"
            ))
        );
        assert_eq!(film.candidates[0].movie.id, 634);

        for extra in ["title_t01.mkv", "title_t02.mkv"] {
            let p = find(&plan, &format!("BRIDGET_JONES_DIARY/{extra}"));
            assert_eq!(p.status, ProposalStatus::Skipped);
            assert_eq!(p.target, None);
        }
        assert_eq!(plan.count(ProposalStatus::Ready), 1);
        assert_eq!(plan.count(ProposalStatus::Skipped), 2);
    }

    #[tokio::test]
    async fn ambiguous_film_needs_a_choice_and_shows_the_best_guess() {
        let plan = plan(vec![FolderItem::Loose {
            file: media("The Thing.mkv", 104.6, None), // 109 min at PAL speed
        }])
        .await;
        let p = find(&plan, "The Thing.mkv");
        assert_eq!(p.status, ProposalStatus::NeedsChoice);
        // Both films called "The Thing" fit; neither can be picked unseen.
        assert_eq!(p.candidates[0].movie.title, "The Thing");
        assert_eq!(p.candidates[1].movie.title, "The Thing");
        assert!(p.target.is_some());
    }

    #[tokio::test]
    async fn loose_file_with_year_is_ready() {
        let plan = plan(vec![FolderItem::Loose {
            file: media("the.thing.1982.mkv", 104.6, None),
        }])
        .await;
        let p = find(&plan, "the.thing.1982.mkv");
        assert_eq!(p.status, ProposalStatus::Ready);
        assert_eq!(
            p.target.as_deref(),
            Some(Path::new(
                "/library/Movies/The Thing (1982) [tmdbid-9100]/The Thing (1982) [tmdbid-9100].mkv"
            ))
        );
    }

    #[tokio::test]
    async fn loose_file_kinds() {
        let mut unreadable_format = media("Bridget Jones's Diary.avi", 0.0, None);
        unreadable_format.info = None;
        let plan = plan(vec![
            FolderItem::Loose {
                file: media("Friends S02E03.mkv", 22.0, None),
            },
            FolderItem::Loose {
                file: media("Bridget Jones Diary Trailer.mkv", 2.5, None),
            },
            FolderItem::Loose {
                file: media("Holiday 2009.mkv", 95.0, None),
            },
            FolderItem::Loose {
                file: unreadable_format,
            },
        ])
        .await;

        let episode = find(&plan, "Friends S02E03.mkv");
        assert_eq!(episode.status, ProposalStatus::Ready);
        assert_eq!(
            episode.target.as_deref(),
            Some(Path::new(
                "/library/Shows/Friends (1994) [tmdbid-100]/Season 02/Friends (1994) S02E03.mkv"
            ))
        );
        let short = find(&plan, "Bridget Jones Diary Trailer.mkv");
        assert_eq!(short.status, ProposalStatus::Unmatched);
        assert!(short.note.as_deref().unwrap().contains("2 minutes"));
        let unknown = find(&plan, "Holiday 2009.mkv");
        assert_eq!(unknown.status, ProposalStatus::Unmatched);
        assert!(unknown.note.as_deref().unwrap().contains("holiday"));
        // No running time to check against: found, but never filed unseen.
        let by_name_only = find(&plan, "Bridget Jones's Diary.avi");
        assert_eq!(by_name_only.status, ProposalStatus::NeedsChoice);
        assert!(
            by_name_only
                .target
                .as_deref()
                .unwrap()
                .to_string_lossy()
                .ends_with(".avi")
        );
    }

    fn targets(plan: &OrganisePlan, folder: &str) -> Vec<String> {
        let folder = PathBuf::from(ROOT).join(folder);
        plan.proposals
            .iter()
            .filter(|p| p.source.starts_with(&folder))
            .map(|p| {
                p.target
                    .as_ref()
                    .map(|t| t.file_name().unwrap().to_string_lossy().into_owned())
                    .unwrap_or_else(|| "-".to_owned())
            })
            .collect()
    }

    #[tokio::test]
    async fn tv_folder_is_mapped_to_episodes() {
        let plan = plan(vec![disc("FRIENDS_S2_D1", &[22.0, 21.5, 22.4, 22.1])]).await;
        assert_eq!(plan.count(ProposalStatus::Ready), 4);
        assert_eq!(
            targets(&plan, "FRIENDS_S2_D1"),
            [
                "Friends (1994) S02E01.mkv",
                "Friends (1994) S02E02.mkv",
                "Friends (1994) S02E03.mkv",
                "Friends (1994) S02E04.mkv"
            ]
        );
        let first = find(&plan, "FRIENDS_S2_D1/title_t00.mkv");
        assert_eq!(
            first.target.as_deref().unwrap().parent().unwrap(),
            Path::new("/library/Shows/Friends (1994) [tmdbid-100]/Season 02")
        );
        let tv = first.tv.as_ref().unwrap();
        assert_eq!(
            (tv.season, tv.episode, tv.last_episode),
            (Some(2), Some(1), None)
        );
        assert!(tv.doubts.is_empty());
    }

    #[tokio::test]
    async fn second_disc_folder_carries_on_from_the_first() {
        let plan = plan(vec![
            disc("FRIENDS_S2_D1", &[22.0, 21.5, 22.4, 22.1]),
            disc("FRIENDS_S2_D2", &[21.8, 22.2, 21.9]),
        ])
        .await;
        assert_eq!(plan.count(ProposalStatus::Ready), 7);
        assert_eq!(
            targets(&plan, "FRIENDS_S2_D2"),
            [
                "Friends (1994) S02E05.mkv",
                "Friends (1994) S02E06.mkv",
                "Friends (1994) S02E07.mkv"
            ]
        );
    }

    #[tokio::test]
    async fn later_disc_alone_needs_a_check_unless_the_library_has_the_earlier_episodes() {
        // Nothing filed yet: a guess, flagged.
        let plan = plan(vec![disc("FRIENDS_S2_D3", &[22.0, 21.5])]).await;
        assert_eq!(plan.count(ProposalStatus::NeedsChoice), 2);
        let first = find(&plan, "FRIENDS_S2_D3/title_t00.mkv");
        assert!(
            first
                .note
                .as_deref()
                .unwrap()
                .contains("not in the library")
        );
        assert!(first.target.is_some(), "the best guess is still shown");

        // Episodes 1 to 8 already in the library: disc 3 starts at 9.
        let library = TempDir::new().unwrap();
        let season = library.path().join("Friends (1994) [tmdbid-100]/Season 02");
        std::fs::create_dir_all(&season).unwrap();
        std::fs::write(season.join("Friends (1994) S02E08.mkv"), b"x").unwrap();
        let plan = plan_folder(
            &scan(vec![disc("FRIENDS_S2_D3", &[22.0, 21.5])]),
            &meta(),
            Libraries {
                movies: Path::new(MOVIES),
                shows: library.path(),
                server: MediaServer::Jellyfin,
            },
        )
        .await
        .unwrap();
        assert_eq!(plan.count(ProposalStatus::Ready), 2);
        assert_eq!(
            targets(&plan, "FRIENDS_S2_D3"),
            ["Friends (1994) S02E09.mkv", "Friends (1994) S02E10.mkv"]
        );
    }

    #[tokio::test]
    async fn episode_files_by_name() {
        let plan = plan(vec![
            FolderItem::Loose {
                file: media("friends.s01e01-e02.dvdrip.mkv", 44.0, None),
            },
            FolderItem::Loose {
                file: media("Unknown Show S01E01.mkv", 22.0, None),
            },
            FolderItem::Loose {
                file: media("Friends S02E03 wrong length.mkv", 95.0, None),
            },
        ])
        .await;

        let double = find(&plan, "friends.s01e01-e02.dvdrip.mkv");
        assert_eq!(double.status, ProposalStatus::Ready);
        assert!(
            double
                .target
                .as_deref()
                .unwrap()
                .ends_with("Season 01/Friends (1994) S01E01-E02.mkv")
        );

        let unknown = find(&plan, "Unknown Show S01E01.mkv");
        assert_eq!(unknown.status, ProposalStatus::Unmatched);
        assert!(unknown.note.as_deref().unwrap().contains("unknown show"));
        assert_eq!(unknown.target, None);

        let wrong = find(&plan, "Friends S02E03 wrong length.mkv");
        assert_eq!(wrong.status, ProposalStatus::NeedsChoice);
        assert!(wrong.note.as_deref().unwrap().contains("length"));
    }

    #[tokio::test]
    async fn tv_folder_for_an_unknown_series_is_unmatched() {
        let plan = plan(vec![disc("SOME_OBSCURE_SHOW_S1_D1", &[22.0, 21.5, 22.4])]).await;
        assert_eq!(plan.count(ProposalStatus::Unmatched), 3);
        let first = find(&plan, "SOME_OBSCURE_SHOW_S1_D1/title_t00.mkv");
        assert!(first.note.as_deref().unwrap().contains("no series found"));
    }

    #[tokio::test]
    async fn two_feature_length_titles_need_a_choice() {
        let plan = plan(vec![disc("BRIDGET_JONES_DIARY", &[93.1, 93.1, 5.0])]).await;
        let main = find(&plan, "BRIDGET_JONES_DIARY/title_t00.mkv");
        assert_eq!(main.status, ProposalStatus::NeedsChoice);
        assert!(main.note.as_deref().unwrap().contains("2 feature-length"));
        assert!(main.target.is_some());
        let other = find(&plan, "BRIDGET_JONES_DIARY/title_t01.mkv");
        assert_eq!(other.status, ProposalStatus::NeedsChoice);
        assert_eq!(other.target, None);
        assert_eq!(plan.count(ProposalStatus::Ready), 0);
    }

    #[tokio::test]
    async fn unclear_folder_is_unmatched() {
        let plan = plan(vec![disc("MYSTERY", &[40.0, 8.0])]).await;
        assert_eq!(plan.count(ProposalStatus::Unmatched), 2);
    }

    #[tokio::test]
    async fn generic_folder_name_falls_back_to_the_title_inside_the_file() {
        let mut item = disc("DVD_VIDEO", &[93.1]);
        if let FolderItem::Disc { files, .. } = &mut item {
            files[0].info.as_mut().unwrap().title = Some("Bridget Jones's Diary".into());
        }
        let plan_with_title = plan(vec![item]).await;
        assert_eq!(plan_with_title.count(ProposalStatus::Ready), 1);

        let plan_without = plan(vec![disc("DVD_VIDEO", &[93.1])]).await;
        let p = find(&plan_without, "DVD_VIDEO/title_t00.mkv");
        assert_eq!(p.status, ProposalStatus::Unmatched);
        assert!(p.note.as_deref().unwrap().contains("says nothing"));
    }

    #[tokio::test]
    async fn organised_and_unreadable_items_pass_through() {
        let plan = plan(vec![
            FolderItem::Organised {
                path: PathBuf::from(ROOT).join("Heat (1995)/Heat (1995).mkv"),
            },
            FolderItem::Unreadable {
                path: PathBuf::from(ROOT).join("broken.mkv"),
                reason: "cut short".into(),
            },
        ])
        .await;
        assert_eq!(
            find(&plan, "Heat (1995)/Heat (1995).mkv").status,
            ProposalStatus::Organised
        );
        let broken = find(&plan, "broken.mkv");
        assert_eq!(broken.status, ProposalStatus::Unreadable);
        assert_eq!(broken.note.as_deref(), Some("cut short"));
        assert_eq!(broken.target, None);
    }

    #[tokio::test]
    async fn existing_destination_is_a_conflict() {
        let library = TempDir::new().unwrap();
        let folder = library
            .path()
            .join("Bridget Jones's Diary (2001) [tmdbid-634]");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("Bridget Jones's Diary (2001) [tmdbid-634].mkv"),
            b"already here",
        )
        .unwrap();

        let plan = plan_folder(
            &scan(vec![disc("BRIDGET_JONES_DIARY", &[93.1])]),
            &meta(),
            Libraries {
                movies: library.path(),
                shows: Path::new(SHOWS),
                server: MediaServer::Jellyfin,
            },
        )
        .await
        .unwrap();

        assert_eq!(plan.count(ProposalStatus::Conflict), 1);
    }

    #[tokio::test]
    async fn proposals_are_sorted_and_metadata_errors_surface() {
        let plan = plan(vec![
            FolderItem::Loose {
                file: media("zebra.mkv", 2.0, None),
            },
            FolderItem::Loose {
                file: media("apple.mkv", 2.0, None),
            },
        ])
        .await;
        let names: Vec<_> = plan
            .proposals
            .iter()
            .map(|p| p.source.file_name().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["apple.mkv", "zebra.mkv"]);

        let result = plan_folder(
            &scan(vec![disc("BRIDGET_JONES_DIARY", &[93.1])]),
            &Broken,
            libraries(),
        )
        .await;
        assert_eq!(result, Err(MetadataError::Unauthorized));
    }

    fn listing(root: &Path) -> Vec<(PathBuf, String)> {
        let mut found = Vec::new();
        let mut stack = vec![root.to_owned()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let contents = std::fs::read_to_string(&path).unwrap();
                    found.push((path, contents));
                }
            }
        }
        found.sort();
        found
    }

    struct Applying {
        _dir: TempDir,
        rips: PathBuf,
        movies: PathBuf,
        shows: PathBuf,
        journals: PathBuf,
    }

    impl Applying {
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            let at = |name: &str| dir.path().join(name);
            let (rips, movies, shows) = (at("rips"), at("Movies"), at("Shows"));
            for folder in [&rips, &movies, &shows] {
                std::fs::create_dir_all(folder).unwrap();
            }
            crate::library::mark_library_root(&movies).unwrap();
            crate::library::mark_library_root(&shows).unwrap();
            Self {
                journals: at("journals"),
                _dir: dir,
                rips,
                movies,
                shows,
            }
        }

        fn libraries(&self) -> Libraries<'_> {
            Libraries {
                movies: &self.movies,
                shows: &self.shows,
                server: MediaServer::Jellyfin,
            }
        }

        fn rip(&self, relative: &str) -> PathBuf {
            let path = self.rips.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, format!("contents of {relative}")).unwrap();
            path
        }

        fn proposal(
            &self,
            source: &Path,
            status: ProposalStatus,
            target: Option<PathBuf>,
        ) -> Proposal {
            Proposal {
                source: source.to_owned(),
                target,
                status,
                candidates: Vec::new(),
                tv: None,
                note: None,
            }
        }
    }

    #[test]
    fn apply_moves_only_ready_rows_and_undo_restores_the_folder_exactly() {
        let a = Applying::new();
        let film = a.rip("HEAT/title_t00.mkv");
        let extra = a.rip("HEAT/title_t01.mkv");
        let episode = a.rip("FRIENDS_S2_D1/title_t00.mkv");
        let unsure = a.rip("The Thing.mkv");
        let film_target = a
            .movies
            .join("Heat (1995) [tmdbid-949]/Heat (1995) [tmdbid-949].mkv");
        let episode_target = a
            .shows
            .join("Friends (1994) [tmdbid-100]/Season 02/Friends (1994) S02E01.mkv");
        let plan = OrganisePlan {
            root: a.rips.clone(),
            proposals: vec![
                a.proposal(&film, ProposalStatus::Ready, Some(film_target.clone())),
                a.proposal(&extra, ProposalStatus::Skipped, None),
                a.proposal(
                    &episode,
                    ProposalStatus::Ready,
                    Some(episode_target.clone()),
                ),
                a.proposal(
                    &unsure,
                    ProposalStatus::NeedsChoice,
                    Some(a.movies.join("The Thing (1982)/The Thing (1982).mkv")),
                ),
            ],
        };
        let before = listing(&a.rips);

        let report = apply_plan(&plan, a.libraries(), &a.journals, &mut |_, _, _| {}).unwrap();

        assert_eq!(report.files.len(), 2, "only the Ready rows");
        assert!(report.files.iter().all(|f| f.result == Applied::Moved));
        assert!(film_target.exists() && episode_target.exists());
        assert!(!film.exists() && !episode.exists());
        assert!(
            extra.exists() && unsure.exists(),
            "everything else is untouched"
        );
        assert!(
            !a.rips.join("FRIENDS_S2_D1").exists(),
            "an emptied folder is removed"
        );
        assert!(
            a.rips.join("HEAT").exists(),
            "a folder with files left is kept"
        );
        assert!(report.journal.as_ref().unwrap().exists());

        let undone = undo_last(&a.journals).unwrap().unwrap();
        assert_eq!(undone.len(), 2);
        assert!(undone.iter().all(|(_, o)| *o == UndoOutcome::Restored));
        assert_eq!(listing(&a.rips), before, "the folder is exactly as it was");
        assert_eq!(
            listing(&a.movies).len(),
            1,
            "only the library marker remains"
        );
        assert_eq!(listing(&a.shows).len(), 1);
        // Undone once; nothing further to undo.
        assert_eq!(undo_last(&a.journals).unwrap(), None);
    }

    #[tokio::test]
    async fn undoing_an_organise_asks_the_media_servers_to_look_again() {
        let a = Applying::new();
        let film = a.rip("HEAT/title_t00.mkv");
        let target = a
            .movies
            .join("Heat (1995) [tmdbid-949]/Heat (1995) [tmdbid-949].mkv");
        let plan = OrganisePlan {
            root: a.rips.clone(),
            proposals: vec![a.proposal(&film, ProposalStatus::Ready, Some(target))],
        };
        apply_plan(&plan, a.libraries(), &a.journals, &mut |_, _, _| {}).unwrap();
        let (jellyfin, request) = crate::outbound::tests::serve_once(204, "").await;
        let settings = Settings {
            jellyfin_url: Some(jellyfin),
            jellyfin_api_key: Some("k".into()),
            ..Settings::default()
        };

        let undone = undo_last_and_refresh(&a.journals, &settings)
            .unwrap()
            .unwrap();

        assert!(undone.iter().all(|(_, o)| *o == UndoOutcome::Restored));
        assert!(film.exists());
        let request = tokio::time::timeout(std::time::Duration::from_secs(5), request)
            .await
            .expect("Jellyfin was asked")
            .unwrap();
        assert!(request.starts_with("POST /Library/Refresh "), "{request}");
        // With nothing left to undo, nothing changed and no one is asked.
        assert_eq!(undo_last_and_refresh(&a.journals, &settings).unwrap(), None);
    }

    #[test]
    fn folder_left_with_only_system_clutter_is_removed() {
        let a = Applying::new();
        let film = a.rip("DIRTY_DANCING/B1_t00.mkv");
        std::fs::write(a.rips.join("DIRTY_DANCING/.DS_Store"), b"finder").unwrap();
        let kept = a.rip("HEAT/title_t00.mkv");
        std::fs::write(a.rips.join("HEAT/.DS_Store"), b"finder").unwrap();
        a.rip("HEAT/notes.txt");
        let plan = OrganisePlan {
            root: a.rips.clone(),
            proposals: vec![
                a.proposal(
                    &film,
                    ProposalStatus::Ready,
                    Some(
                        a.movies
                            .join("Dirty Dancing (1987)/Dirty Dancing (1987).mkv"),
                    ),
                ),
                a.proposal(
                    &kept,
                    ProposalStatus::Ready,
                    Some(a.movies.join("Heat (1995)/Heat (1995).mkv")),
                ),
            ],
        };

        apply_plan(&plan, a.libraries(), &a.journals, &mut |_, _, _| {}).unwrap();

        assert!(
            !a.rips.join("DIRTY_DANCING").exists(),
            "only clutter was left"
        );
        assert!(
            a.rips.join("HEAT/notes.txt").exists(),
            "a real file keeps its folder"
        );
        assert!(
            a.rips.join("HEAT/.DS_Store").exists(),
            "and nothing in it is touched"
        );
    }

    #[test]
    fn apply_never_overwrites_and_reports_each_file() {
        let a = Applying::new();
        let clash = a.rip("clash.mkv");
        let same = a.rip("same.mkv");
        let outside = a.rip("outside.mkv");
        let clash_target = a.movies.join("Clash/Clash.mkv");
        let same_target = a.movies.join("Same/Same.mkv");
        std::fs::create_dir_all(clash_target.parent().unwrap()).unwrap();
        std::fs::write(&clash_target, "a different film put here since planning").unwrap();
        std::fs::create_dir_all(same_target.parent().unwrap()).unwrap();
        std::fs::write(&same_target, "contents of same.mkv").unwrap();
        let plan = OrganisePlan {
            root: a.rips.clone(),
            proposals: vec![
                a.proposal(&clash, ProposalStatus::Ready, Some(clash_target.clone())),
                a.proposal(&same, ProposalStatus::Ready, Some(same_target)),
                a.proposal(
                    &outside,
                    ProposalStatus::Ready,
                    Some(a.rips.join("elsewhere.mkv")),
                ),
            ],
        };

        let report = apply_plan(&plan, a.libraries(), &a.journals, &mut |_, _, _| {}).unwrap();

        let result = |source: &Path| {
            report
                .files
                .iter()
                .find(|f| f.source == source)
                .map(|f| f.result.clone())
                .unwrap()
        };
        assert!(matches!(result(&clash), Applied::Failed { .. }));
        assert_eq!(result(&same), Applied::AlreadyInLibrary);
        assert!(matches!(result(&outside), Applied::Failed { .. }));
        assert_eq!(
            std::fs::read_to_string(&clash_target).unwrap(),
            "a different film put here since planning"
        );
        assert!(clash.exists() && same.exists() && outside.exists());
        // Nothing moved, so no journal is left behind and there is nothing to undo.
        assert_eq!(report.journal, None);
        assert_eq!(undo_last(&a.journals).unwrap(), None);
    }

    #[test]
    fn apply_stops_before_moving_if_the_library_is_not_reachable() {
        let a = Applying::new();
        let film = a.rip("film.mkv");
        std::fs::remove_file(a.movies.join(crate::library::LIBRARY_MARKER)).unwrap();
        let plan = OrganisePlan {
            root: a.rips.clone(),
            proposals: vec![a.proposal(
                &film,
                ProposalStatus::Ready,
                Some(a.movies.join("Film/Film.mkv")),
            )],
        };
        let report = apply_plan(&plan, a.libraries(), &a.journals, &mut |_, _, _| {}).unwrap();
        assert!(matches!(report.files[0].result, Applied::Failed { .. }));
        assert!(film.exists());
    }

    fn guessed(files: &[&str]) -> OrganisePlan {
        OrganisePlan {
            root: ROOT.into(),
            proposals: files
                .iter()
                .map(|f| {
                    Proposal::plain(
                        &PathBuf::from(ROOT).join(f),
                        ProposalStatus::NeedsChoice,
                        "not certain enough to file without a check",
                    )
                })
                .collect(),
        }
    }

    fn thing() -> Correction {
        Correction::Film {
            choice: MovieChoice {
                tmdb_id: 9100,
                title: "The Thing".into(),
                year: Some(1982),
                poster_path: None,
            },
        }
    }

    const THING: &str =
        "/library/Movies/The Thing (1982) [tmdbid-9100]/The Thing (1982) [tmdbid-9100].mkv";

    #[tokio::test]
    async fn a_film_chosen_by_hand_is_ready_to_file() {
        let mut plan = guessed(&["DISC/title_t00.mkv"]);
        let source = PathBuf::from(ROOT).join("DISC/title_t00.mkv");
        let row = correct(&mut plan, &source, thing(), &shows(), libraries())
            .await
            .unwrap();
        assert_eq!(row.status, ProposalStatus::Ready);
        assert_eq!(row.target, Some(PathBuf::from(THING)));
        assert_eq!(row.candidates[0].movie.id, 9100);
        assert_eq!(row.note, None);
        assert_eq!(plan.proposals[0], row);
    }

    #[tokio::test]
    async fn a_rename_keeps_the_folder_and_the_extension() {
        let mut plan = guessed(&["DISC/title_t00.mkv"]);
        let source = PathBuf::from(ROOT).join("DISC/title_t00.mkv");
        correct(&mut plan, &source, thing(), &shows(), libraries())
            .await
            .unwrap();
        let rename = |name: &str| Correction::Rename { name: name.into() };
        let row = correct(
            &mut plan,
            &source,
            rename(" The Thing - Director's Cut.mkv "),
            &shows(),
            libraries(),
        )
        .await
        .unwrap();
        assert_eq!(
            row.target,
            Some(PathBuf::from(
                "/library/Movies/The Thing (1982) [tmdbid-9100]/The Thing - Director's Cut.mkv"
            ))
        );
        assert_eq!(row.status, ProposalStatus::Ready);
        for empty in ["", "  ", ".mkv"] {
            let refused = correct(&mut plan, &source, rename(empty), &shows(), libraries()).await;
            assert!(
                matches!(refused, Err(CorrectionError::EmptyName)),
                "{empty:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_file_with_no_destination_cannot_be_renamed() {
        let mut plan = guessed(&["DISC/title_t00.mkv"]);
        let source = PathBuf::from(ROOT).join("DISC/title_t00.mkv");
        let refused = correct(
            &mut plan,
            &source,
            Correction::Rename {
                name: "Film".into(),
            },
            &shows(),
            libraries(),
        )
        .await;
        assert!(matches!(refused, Err(CorrectionError::NothingToRename)));
    }

    #[tokio::test]
    async fn an_episode_chosen_by_hand_is_filed_under_its_series() {
        let mut plan = guessed(&["holiday.mkv"]);
        let source = PathBuf::from(ROOT).join("holiday.mkv");
        let episode = |episode, last_episode| Correction::Episode {
            series_id: 100,
            season: 2,
            episode,
            last_episode,
        };
        let row = correct(&mut plan, &source, episode(3, None), &shows(), libraries())
            .await
            .unwrap();
        assert_eq!(row.status, ProposalStatus::Ready);
        assert_eq!(
            row.target,
            Some(PathBuf::from(
                "/library/Shows/Friends (1994) [tmdbid-100]/Season 02/Friends (1994) S02E03.mkv"
            ))
        );
        let tv = row.tv.unwrap();
        assert_eq!((tv.season, tv.episode), (Some(2), Some(3)));
        assert_eq!(tv.series.unwrap().name, "Friends");

        let missing = correct(&mut plan, &source, episode(30, None), &shows(), libraries()).await;
        assert!(matches!(
            missing,
            Err(CorrectionError::NoSuchEpisode(2, 30))
        ));
        let double = correct(
            &mut plan,
            &source,
            episode(3, Some(4)),
            &shows(),
            libraries(),
        )
        .await
        .unwrap();
        assert!(
            double
                .target
                .unwrap()
                .ends_with("Friends (1994) S02E03-E04.mkv")
        );
    }

    #[tokio::test]
    async fn two_files_chosen_as_one_film_do_not_both_go() {
        let mut plan = guessed(&["A/title_t00.mkv", "B/title_t00.mkv"]);
        for folder in ["A", "B"] {
            let source = PathBuf::from(ROOT).join(folder).join("title_t00.mkv");
            correct(&mut plan, &source, thing(), &shows(), libraries())
                .await
                .unwrap();
        }
        assert_eq!(plan.proposals[0].status, ProposalStatus::Ready);
        assert_eq!(plan.proposals[1].status, ProposalStatus::Conflict);
        assert_eq!(plan.count(ProposalStatus::Ready), 1);
    }

    #[tokio::test]
    async fn a_file_can_be_left_where_it_is_and_unreadable_ones_are_never_moved() {
        let mut plan = guessed(&["A/title_t00.mkv"]);
        let source = PathBuf::from(ROOT).join("A/title_t00.mkv");
        correct(&mut plan, &source, thing(), &shows(), libraries())
            .await
            .unwrap();
        let row = correct(&mut plan, &source, Correction::Leave, &shows(), libraries())
            .await
            .unwrap();
        assert_eq!(row.status, ProposalStatus::Skipped);
        assert_eq!(row.target, None);

        plan.proposals[0].status = ProposalStatus::Unreadable;
        let refused = correct(&mut plan, &source, thing(), &shows(), libraries()).await;
        assert!(matches!(refused, Err(CorrectionError::Unreadable)));
        let elsewhere = PathBuf::from(ROOT).join("nowhere.mkv");
        let refused = correct(&mut plan, &elsewhere, thing(), &shows(), libraries()).await;
        assert!(matches!(refused, Err(CorrectionError::NotInPlan)));
    }

    #[tokio::test]
    async fn a_film_clash_renamed_is_ready_and_an_episode_clash_renamed_is_not() {
        let a = Applying::new();
        let film = a.rip("DISC/title_t00.mkv");
        let episode = a.rip("Friends 2x03.mkv");
        let in_library = |root: &Path, relative: &str| {
            let path = root.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"the copy already filed").unwrap();
        };
        in_library(
            &a.movies,
            "The Thing (1982) [tmdbid-9100]/The Thing (1982) [tmdbid-9100].mkv",
        );
        in_library(
            &a.shows,
            "Friends (1994) [tmdbid-100]/Season 02/Friends (1994) S02E03.mkv",
        );
        let mut plan = OrganisePlan {
            root: a.rips.clone(),
            proposals: vec![
                a.proposal(&film, ProposalStatus::NeedsChoice, None),
                a.proposal(&episode, ProposalStatus::NeedsChoice, None),
            ],
        };
        let rename = |name: &str| Correction::Rename { name: name.into() };

        let row = correct(&mut plan, &film, thing(), &shows(), a.libraries())
            .await
            .unwrap();
        assert_eq!(row.status, ProposalStatus::Conflict);
        let row = correct(
            &mut plan,
            &film,
            rename("The Thing (1982) - Director's Cut"),
            &shows(),
            a.libraries(),
        )
        .await
        .unwrap();
        assert_eq!(row.status, ProposalStatus::Ready);

        let chosen = Correction::Episode {
            series_id: 100,
            season: 2,
            episode: 3,
            last_episode: None,
        };
        let row = correct(&mut plan, &episode, chosen, &shows(), a.libraries())
            .await
            .unwrap();
        assert_eq!(row.status, ProposalStatus::Conflict);
        // Still S02E03 under another name: the library already has it.
        let row = correct(
            &mut plan,
            &episode,
            rename("Friends (1994) S02E03 - Another Copy"),
            &shows(),
            a.libraries(),
        )
        .await
        .unwrap();
        assert_eq!(row.status, ProposalStatus::Conflict);
    }
}
