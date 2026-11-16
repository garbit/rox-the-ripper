//! Plan how to file a folder of earlier rips into the library.
//!
//! Planning only reads. It produces one proposal per file found, which a
//! person reviews before anything is moved.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::classify::{DiscKind, DropReason, TitleFacts, classify};
use crate::identify::{
    LabelInfo, Metadata, MetadataError, MovieCandidate, MovieEvidence, identify_movie, parse_label,
};
use crate::library::MovieName;
use crate::source::folder::has_episode_code;
use crate::source::{FolderItem, FolderScan, MediaFile};

const MIN_FEATURE_SECS: u32 = 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    /// Matched with confidence; moved when the plan is applied.
    Ready,
    /// Candidates were found, but a person needs to choose.
    NeedsChoice,
    /// Nothing usable was found.
    Unmatched,
    /// The destination already holds a file.
    Conflict,
    /// Looks like TV episodes; episode mapping is not built yet.
    TvPending,
    /// Bonus material, a duplicate or a play-all title. Left in place.
    Skipped,
    /// Already in Jellyfin's layout. Left alone.
    Organised,
    /// Cannot be read. Never moved.
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Proposal {
    pub source: PathBuf,
    /// Where the file would go. For `NeedsChoice` this is the best guess.
    pub target: Option<PathBuf>,
    pub status: ProposalStatus,
    /// Film candidates, best first.
    pub candidates: Vec<MovieCandidate>,
    pub note: Option<String>,
}

impl Proposal {
    fn plain(source: &Path, status: ProposalStatus, note: impl Into<String>) -> Self {
        Self {
            source: source.to_owned(),
            target: None,
            status,
            candidates: Vec::new(),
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

/// Build a plan for everything in `scan`. Films would go under `movies_root`.
pub async fn plan_folder(
    scan: &FolderScan,
    meta: &impl Metadata,
    movies_root: &Path,
) -> Result<OrganisePlan, MetadataError> {
    let mut proposals = Vec::new();
    for item in &scan.items {
        match item {
            FolderItem::Organised { path } => proposals.push(Proposal {
                source: path.clone(),
                target: None,
                status: ProposalStatus::Organised,
                candidates: Vec::new(),
                note: None,
            }),
            FolderItem::Unreadable { path, reason } => {
                proposals.push(Proposal::plain(path, ProposalStatus::Unreadable, reason));
            }
            FolderItem::Loose { file } => {
                proposals.push(plan_loose(file, meta, movies_root).await?);
            }
            FolderItem::Disc { path, files } => {
                proposals.extend(plan_disc(path, files, meta, movies_root).await?);
            }
        }
    }
    proposals.sort_by(|a, b| a.source.cmp(&b.source));
    Ok(OrganisePlan {
        root: scan.root.clone(),
        proposals,
    })
}

async fn plan_loose(
    file: &MediaFile,
    meta: &impl Metadata,
    movies_root: &Path,
) -> Result<Proposal, MetadataError> {
    let stem = stem_of(&file.path);
    if has_episode_code(&stem) {
        return Ok(Proposal::plain(
            &file.path,
            ProposalStatus::TvPending,
            "named like a TV episode; episode mapping is not available yet",
        ));
    }
    if let Some(secs) = duration_of(file)
        && secs < MIN_FEATURE_SECS
    {
        return Ok(Proposal::plain(
            &file.path,
            ProposalStatus::Unmatched,
            format!(
                "{} minutes long: too short to be a film, so it may be an episode or an extra",
                secs / 60
            ),
        ));
    }
    plan_movie(file, parse_label(&stem), meta, movies_root).await
}

async fn plan_disc(
    folder: &Path,
    files: &[MediaFile],
    meta: &impl Metadata,
    movies_root: &Path,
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
            let mut proposal = plan_movie(
                main_file,
                folder_label(folder, main_file),
                meta,
                movies_root,
            )
            .await?;
            if !alternates.is_empty() {
                if proposal.status == ProposalStatus::Ready {
                    proposal.status = ProposalStatus::NeedsChoice;
                }
                proposal.note = Some(format!(
                    "this folder holds {} feature-length titles; choose which to keep",
                    alternates.len() + 1
                ));
                for id in alternates {
                    proposals.push(Proposal::plain(
                        &file(*id).path,
                        ProposalStatus::NeedsChoice,
                        "another feature-length title from the same disc",
                    ));
                }
            }
            proposals.push(proposal);
        }
        DiscKind::Tv { episodes, .. } => {
            for id in episodes {
                proposals.push(Proposal::plain(
                    &file(*id).path,
                    ProposalStatus::TvPending,
                    "looks like a TV episode; episode mapping is not available yet",
                ));
            }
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

async fn plan_movie(
    file: &MediaFile,
    label: LabelInfo,
    meta: &impl Metadata,
    movies_root: &Path,
) -> Result<Proposal, MetadataError> {
    let evidence = MovieEvidence {
        label: &label,
        duration_secs: duration_of(file),
        frame_rate: file.info.as_ref().and_then(|info| info.frame_rate),
    };
    let identification = identify_movie(meta, &evidence).await?;

    let Some(best) = identification.best() else {
        let note = if label.generic {
            "the name says nothing about the content".to_owned()
        } else {
            format!("no film found for \"{}\"", label.query)
        };
        return Ok(Proposal::plain(&file.path, ProposalStatus::Unmatched, note));
    };

    let extension = file
        .path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mkv");
    let target = MovieName {
        title: &best.movie.title,
        year: best.movie.year,
        tmdb_id: best.movie.id,
    }
    .file_path(movies_root, None, extension);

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
        note,
    })
}

fn duration_of(file: &MediaFile) -> Option<u32> {
    file.info.as_ref()?.duration_secs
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
    use crate::identify::testing::{Broken, Fake};
    use crate::media::MediaInfo;

    const ROOT: &str = "/rips";
    const MOVIES: &str = "/library/Movies";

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
        plan_folder(&scan(items), &films(), Path::new(MOVIES))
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

        assert_eq!(
            find(&plan, "Friends S02E03.mkv").status,
            ProposalStatus::TvPending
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

    #[tokio::test]
    async fn tv_folder_waits_for_tv_support() {
        let plan = plan(vec![disc("FRIENDS_S2_D1", &[22.0, 21.5, 22.4, 22.1])]).await;
        assert_eq!(plan.count(ProposalStatus::TvPending), 4);
        assert_eq!(plan.proposals.len(), 4);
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
            &films(),
            library.path(),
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
            Path::new(MOVIES),
        )
        .await;
        assert_eq!(result, Err(MetadataError::Unauthorized));
    }
}
