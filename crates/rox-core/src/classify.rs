//! Decide what a group of titles is: a film, a set of TV episodes, or unclear.
//!
//! Works on durations and sizes only, so the same logic serves a scanned disc
//! and a folder of already-ripped files. All thresholds are starting values to
//! be tuned against real discs.

use serde::{Deserialize, Serialize};

/// The facts about one title that classification needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleFacts {
    pub id: u32,
    pub duration_secs: u32,
    pub size_bytes: Option<u64>,
    /// MakeMKV's segment map: cell ranges within the title's own title set.
    pub segments_map: Option<String>,
    /// Position in the disc's own ordering (original title id, or file order).
    pub order: u32,
    /// The clips a Blu-ray title plays, numbered across the whole disc:
    /// `None` on a DVD, whose segment maps say nothing of what two titles
    /// share, and wherever the map cannot be read.
    pub clips: Option<Vec<u32>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum DiscKind {
    /// A film. `alternates` are other feature-length titles (a second cut, or a
    /// fullscreen version); when present the choice of `main` is a guess.
    Movie { main: u32, alternates: Vec<u32> },
    /// TV episodes in disc order. `doubles` are ids from `episodes` that run
    /// about twice the usual length and probably hold two episodes. `long`
    /// are ids from `episodes` that run longer than the rest without being
    /// double: a long pilot or finale, or else a bonus feature, which only
    /// the series' listing can tell apart.
    Tv {
        episodes: Vec<u32>,
        doubles: Vec<u32>,
        #[serde(default)]
        long: Vec<u32>,
    },
    /// Not clear enough to act on without a person.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DropReason {
    /// Same content as another title.
    Duplicate,
    /// A "play all" title: the other titles joined together.
    PlayAll,
    /// Too short or too unlike the main content to be part of it.
    Extra,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Classification {
    pub kind: DiscKind,
    /// Titles set aside, with the reason.
    pub dropped: Vec<(u32, DropReason)>,
}

/// The shortest a film runs.
pub(crate) const MIN_FEATURE_SECS: u32 = 60 * 60;
const TV_MEDIAN_RANGE_SECS: std::ops::RangeInclusive<u32> = (18 * 60)..=(75 * 60);
const CLUSTER_TOLERANCE: f64 = 0.20;
const MAX_ALTERNATES: usize = 2;
/// Subset search for play-all detection is exponential; skip it beyond this.
const MAX_PLAY_ALL_PARTS: usize = 16;

pub fn classify(titles: &[TitleFacts]) -> Classification {
    let mut dropped = Vec::new();
    let mut live: Vec<&TitleFacts> = titles.iter().filter(|t| t.duration_secs > 0).collect();

    drop_duplicates(&mut live, &mut dropped);
    drop_play_all(&mut live, &mut dropped);
    drop_pieces_of_features(&mut live, &mut dropped);

    let kind = decide(&live, &mut dropped);
    dropped.sort_by_key(|(id, _)| *id);
    Classification { kind, dropped }
}

fn drop_duplicates(live: &mut Vec<&TitleFacts>, dropped: &mut Vec<(u32, DropReason)>) {
    let mut kept: Vec<&TitleFacts> = Vec::new();
    for title in live.drain(..) {
        if kept.iter().any(|k| same_content(k, title)) {
            dropped.push((title.id, DropReason::Duplicate));
        } else {
            kept.push(title);
        }
    }
    *live = kept;
}

/// Two titles hold the same content when their length and size both match.
///
/// A segment map alone proves nothing: on a DVD it counts cells within the
/// title's own title set, so unrelated titles often share one (four different
/// trailers can all be `1-2`). It is only used to rule a match out.
fn same_content(a: &TitleFacts, b: &TitleFacts) -> bool {
    let same_length = a.duration_secs.abs_diff(b.duration_secs) <= 1;
    let same_size = match (a.size_bytes, b.size_bytes) {
        (Some(sa), Some(sb)) if sa > 0 && sb > 0 => {
            (sa.abs_diff(sb) as f64) / (sa.max(sb) as f64) <= 0.005
        }
        _ => false,
    };
    let maps_agree = match (&a.segments_map, &b.segments_map) {
        (Some(ma), Some(mb)) => ma == mb,
        _ => true,
    };
    same_length && same_size && maps_agree
}

/// Remove titles whose length is the sum of two or more others.
///
/// A play-all title is built from the same segments as the episodes, so its
/// length matches their total almost exactly; the tolerance only covers the
/// rounding of each duration to whole seconds. The parts must also be of
/// similar length, as episodes are: a special edition's dozen extras of all
/// lengths can often be picked to add up to the film by chance.
fn drop_play_all(live: &mut Vec<&TitleFacts>, dropped: &mut Vec<(u32, DropReason)>) {
    loop {
        let Some((longest_idx, longest)) = live
            .iter()
            .enumerate()
            .max_by_key(|(_, t)| t.duration_secs)
            .map(|(i, t)| (i, *t))
        else {
            return;
        };
        let others: Vec<u32> = live
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != longest_idx)
            .map(|(_, t)| t.duration_secs)
            .collect();
        if !is_sum_of_subset(longest.duration_secs, &others) {
            return;
        }
        dropped.push((longest.id, DropReason::PlayAll));
        live.remove(longest_idx);
    }
}

/// Set aside a Blu-ray's titles that are pieces of a film, which MakeMKV
/// lists as titles of their own. Several of about one length look like
/// episodes and outvote the film (an Alien Resurrection disc with two cuts
/// was taken for six episodes).
///
/// A TV disc's "play all" is built from its episodes' clips too, so this
/// acts only on clear signs of a film. There must be two cuts: titles of an
/// hour or more that play mostly the same clips. And two of the short titles
/// must overlap as runs of one cut: one starts partway through the other and
/// carries on past its end, as the stretches of a film MakeMKV cuts up do.
/// Episodes follow each other in a "play all" without overlapping. With both
/// signs, every short title that only plays clips of the cuts is a piece.
/// Without them nothing changes.
fn drop_pieces_of_features(live: &mut Vec<&TitleFacts>, dropped: &mut Vec<(u32, DropReason)>) {
    let features: Vec<&Vec<u32>> = live
        .iter()
        .filter(|t| t.duration_secs >= MIN_FEATURE_SECS)
        .filter_map(|t| t.clips.as_ref().filter(|c| !c.is_empty()))
        .collect();
    let mut pieces: Vec<u32> = Vec::new();
    for group in cuts_of_one_film(&features) {
        let inside: Vec<&TitleFacts> = live
            .iter()
            .filter(|t| t.duration_secs < MIN_FEATURE_SECS)
            .filter(|t| {
                t.clips.as_ref().is_some_and(|c| {
                    !c.is_empty()
                        && c.iter()
                            .all(|clip| group.iter().any(|cut| cut.contains(clip)))
                })
            })
            .copied()
            .collect();
        let overlapping = inside.iter().enumerate().any(|(i, a)| {
            inside[i + 1..].iter().any(|b| {
                group.iter().any(|cut| {
                    overlap_as_runs(
                        cut,
                        a.clips.as_deref().unwrap_or_default(),
                        b.clips.as_deref().unwrap_or_default(),
                    )
                })
            })
        });
        if overlapping {
            pieces.extend(inside.iter().map(|t| t.id));
        }
    }
    live.retain(|t| {
        let piece = pieces.contains(&t.id);
        if piece {
            dropped.push((t.id, DropReason::Extra));
        }
        !piece
    });
}

/// The feature-length titles in groups of two or more that play mostly the
/// same clips: at least half of the clips of the one with fewer. Cuts of one
/// film share most of it; a film and another film on the disc do not.
fn cuts_of_one_film<'a>(features: &[&'a Vec<u32>]) -> Vec<Vec<&'a Vec<u32>>> {
    let alike = |a: &Vec<u32>, b: &Vec<u32>| {
        let distinct = |c: &Vec<u32>| {
            let mut d = c.clone();
            d.sort_unstable();
            d.dedup();
            d
        };
        let (a, b) = (distinct(a), distinct(b));
        let shared = a.iter().filter(|clip| b.contains(clip)).count();
        shared * 2 >= a.len().min(b.len())
    };
    let mut group_of: Vec<usize> = (0..features.len()).collect();
    for i in 0..features.len() {
        for j in i + 1..features.len() {
            if alike(features[i], features[j]) {
                let (from, to) = (group_of[j], group_of[i]);
                for g in group_of.iter_mut().filter(|g| **g == from) {
                    *g = to;
                }
            }
        }
    }
    let mut groups: Vec<Vec<&Vec<u32>>> = Vec::new();
    for g in 0..features.len() {
        let group: Vec<&Vec<u32>> = (0..features.len())
            .filter(|&i| group_of[i] == g)
            .map(|i| features[i])
            .collect();
        if group.len() >= 2 {
            groups.push(group);
        }
    }
    groups
}

/// True when `a` and `b` each play an unbroken run of `cut`'s clips and the
/// runs overlap without either holding the other: one starts inside the
/// other and ends after it.
fn overlap_as_runs(cut: &[u32], a: &[u32], b: &[u32]) -> bool {
    let runs = |part: &[u32]| -> Vec<usize> {
        if part.is_empty() || part.len() > cut.len() {
            return Vec::new();
        }
        (0..=cut.len() - part.len())
            .filter(|&at| cut[at..at + part.len()] == *part)
            .collect()
    };
    let (ra, rb) = (runs(a), runs(b));
    let partly =
        |s1: usize, l1: usize, s2: usize, l2: usize| s1 < s2 && s2 < s1 + l1 && s1 + l1 < s2 + l2;
    ra.iter().any(|&sa| {
        rb.iter()
            .any(|&sb| partly(sa, a.len(), sb, b.len()) || partly(sb, b.len(), sa, a.len()))
    })
}

fn is_sum_of_subset(target: u32, parts: &[u32]) -> bool {
    if parts.len() < 2 || parts.len() > MAX_PLAY_ALL_PARTS {
        return false;
    }
    (1u32..(1 << parts.len())).any(|mask| {
        let count = mask.count_ones();
        if count < 2 {
            return false;
        }
        let chosen: Vec<u32> = parts
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & (1 << i) != 0)
            .map(|(_, d)| *d)
            .collect();
        let sum: u32 = chosen.iter().sum();
        sum.abs_diff(target) <= count + 2 && similar_lengths(&chosen)
    })
}

/// The longest part runs at most this many times as long as the shortest.
/// Episodes vary a little (and a double episode runs twice as long); a film's
/// extras vary far more.
const PLAY_ALL_SPREAD: f64 = 2.2;

fn similar_lengths(parts: &[u32]) -> bool {
    let (Some(&shortest), Some(&longest)) = (parts.iter().min(), parts.iter().max()) else {
        return false;
    };
    shortest > 0 && f64::from(longest) <= f64::from(shortest) * PLAY_ALL_SPREAD
}

fn decide(live: &[&TitleFacts], dropped: &mut Vec<(u32, DropReason)>) -> DiscKind {
    let mut by_length: Vec<&TitleFacts> = live.to_vec();
    by_length.sort_by_key(|t| std::cmp::Reverse(t.duration_secs));
    let Some(longest) = by_length.first().copied() else {
        return DiscKind::Unknown;
    };
    let second = by_length.get(1).map_or(0, |t| t.duration_secs);

    let cluster = best_cluster(live);
    let dominant_feature =
        longest.duration_secs >= MIN_FEATURE_SECS && longest.duration_secs >= second * 2;

    // A film's disc often carries a few featurettes of about the same
    // length, which look like episodes. They are not, when a feature beside
    // them holds more than all of them put together.
    let cluster = cluster.filter(|cluster| !outweighed_by_a_feature(cluster, live));

    if dominant_feature {
        // A feature plus three or more episode-like titles could be a TV disc
        // with a feature-length pilot. Do not guess.
        if cluster.as_ref().is_some_and(|c| c.members.len() >= 3) {
            return DiscKind::Unknown;
        }
        drop_rest(live, &[longest.id], dropped);
        return DiscKind::Movie {
            main: longest.id,
            alternates: Vec::new(),
        };
    }

    if let Some(cluster) = cluster {
        let lo = (f64::from(cluster.median) * 2.0 * (1.0 - CLUSTER_TOLERANCE)) as u32;
        let hi = (f64::from(cluster.median) * 2.0 * (1.0 + CLUSTER_TOLERANCE)) as u32;
        let doubles: Vec<u32> = live
            .iter()
            .filter(|t| !cluster.members.contains(&t.id))
            .filter(|t| (lo..=hi).contains(&t.duration_secs))
            .map(|t| t.id)
            .collect();
        // Longer than the episodes but not twice as long: a series' first
        // or last episode often is, so it is kept rather than set aside.
        let longest_member = live
            .iter()
            .filter(|t| cluster.members.contains(&t.id))
            .map(|t| t.duration_secs)
            .max()
            .unwrap_or(cluster.median);
        let long: Vec<u32> = live
            .iter()
            .filter(|t| !cluster.members.contains(&t.id))
            .filter(|t| t.duration_secs > longest_member && t.duration_secs < lo)
            .map(|t| t.id)
            .collect();

        let mut episodes: Vec<&TitleFacts> = live
            .iter()
            .filter(|t| {
                cluster.members.contains(&t.id) || doubles.contains(&t.id) || long.contains(&t.id)
            })
            .copied()
            .collect();
        episodes.sort_by_key(|t| (t.order, t.id));
        let episodes: Vec<u32> = episodes.iter().map(|t| t.id).collect();
        drop_rest(live, &episodes, dropped);
        return DiscKind::Tv {
            episodes,
            doubles,
            long,
        };
    }

    // No dominant feature and no episode cluster: several feature-length titles
    // (two cuts, or widescreen and fullscreen).
    let features: Vec<&TitleFacts> = by_length
        .iter()
        .filter(|t| t.duration_secs >= MIN_FEATURE_SECS)
        .copied()
        .collect();
    // Another cut of a film is about the film's size. A feature-length
    // title a fraction of it is something else: the film again as a small
    // picture inside a commentary, say.
    // A size of nothing is a size that was not reported.
    let largest = features.iter().filter_map(|t| known_size(t)).max();
    let features: Vec<&TitleFacts> = features
        .into_iter()
        .filter(|t| match (known_size(t), largest) {
            (Some(size), Some(largest)) => size.saturating_mul(ALTERNATE_SIZE_SHARE) >= largest,
            _ => true,
        })
        .collect();
    if features.is_empty() || features.len() > MAX_ALTERNATES + 1 {
        return DiscKind::Unknown;
    }
    let ids: Vec<u32> = features.iter().map(|t| t.id).collect();
    drop_rest(live, &ids, dropped);
    DiscKind::Movie {
        main: ids[0],
        alternates: ids[1..].to_vec(),
    }
}

/// A second cut of a film is at least one part in this many of the size of
/// the largest feature-length title.
const ALTERNATE_SIZE_SHARE: u64 = 3;

/// A title's size, when one was reported.
fn known_size(title: &TitleFacts) -> Option<u64> {
    title.size_bytes.filter(|size| *size > 0)
}

/// True when a feature-length title, too long to be a double episode, holds
/// half as much again as every title of the cluster put together, and half
/// as much again for each second it runs. Such a title is not the episodes
/// played in a row, which would be about their size, nor a pilot or a
/// special, which is recorded like the episodes: it is a film, and the
/// cluster is its extras. Nothing is concluded from unknown sizes.
fn outweighed_by_a_feature(cluster: &Cluster, live: &[&TitleFacts]) -> bool {
    let members: Option<Vec<(u64, u32)>> = live
        .iter()
        .filter(|t| cluster.members.contains(&t.id))
        .map(|t| Some((known_size(t)?, t.duration_secs)))
        .collect();
    let Some(members) = members else {
        return false;
    };
    let together: u64 = members.iter().map(|(size, _)| size).sum();
    let running: u64 = members.iter().map(|(_, secs)| u64::from(*secs)).sum();
    let double = f64::from(cluster.median) * 2.0 * (1.0 + CLUSTER_TOLERANCE);
    live.iter().any(|t| {
        t.duration_secs >= MIN_FEATURE_SECS
            && f64::from(t.duration_secs) > double
            && known_size(t).is_some_and(|size| {
                let heavier = size.saturating_mul(2) > together.saturating_mul(3);
                // Bytes for each second, compared without dividing.
                let denser = u128::from(size) * u128::from(running) * 2
                    > u128::from(together) * u128::from(t.duration_secs) * 3;
                heavier && denser
            })
    })
}

fn drop_rest(live: &[&TitleFacts], keep: &[u32], dropped: &mut Vec<(u32, DropReason)>) {
    dropped.extend(
        live.iter()
            .filter(|t| !keep.contains(&t.id))
            .map(|t| (t.id, DropReason::Extra)),
    );
}

struct Cluster {
    members: Vec<u32>,
    median: u32,
}

/// The largest group of two or more titles of similar length whose median is
/// in the range typical of a TV episode.
fn best_cluster(live: &[&TitleFacts]) -> Option<Cluster> {
    let mut best: Option<Cluster> = None;
    for centre in live {
        let c = f64::from(centre.duration_secs);
        let mut members: Vec<&TitleFacts> = live
            .iter()
            .filter(|t| {
                let d = f64::from(t.duration_secs);
                d >= c * (1.0 - CLUSTER_TOLERANCE) && d <= c * (1.0 + CLUSTER_TOLERANCE)
            })
            .copied()
            .collect();
        if members.len() < 2 {
            continue;
        }
        members.sort_by_key(|t| t.duration_secs);
        let median = members[members.len() / 2].duration_secs;
        if !TV_MEDIAN_RANGE_SECS.contains(&median) {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|b| members.len() > b.members.len())
        {
            best = Some(Cluster {
                members: members.iter().map(|t| t.id).collect(),
                median,
            });
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(durations_min: &[f64]) -> Vec<TitleFacts> {
        durations_min
            .iter()
            .enumerate()
            .map(|(i, m)| TitleFacts {
                id: i as u32,
                duration_secs: (m * 60.0) as u32,
                size_bytes: Some((m * 60.0 * 600_000.0) as u64 + i as u64 * 50_000_000),
                segments_map: None,
                clips: None,
                order: i as u32,
            })
            .collect()
    }

    /// Blu-ray titles: id, length, size, and the clips each plays.
    fn blu_ray(listed: &[(u32, u32, u64, &[u32])]) -> Vec<TitleFacts> {
        listed
            .iter()
            .map(|&(id, duration_secs, size, clips)| TitleFacts {
                id,
                duration_secs,
                size_bytes: Some(size),
                segments_map: None,
                order: id,
                clips: Some(clips.to_vec()),
            })
            .collect()
    }

    /// Alien Resurrection on Blu-ray, as MakeMKV listed it on 2026-12-24:
    /// two cuts seven minutes apart, and pieces of them as playlists and
    /// bare clips, six of them 16 to 20 minutes long. It was taken for six
    /// TV episodes.
    #[test]
    fn pieces_of_a_blu_rays_two_cuts_are_not_episodes() {
        const SPECIAL: &[u32] = &[
            750, 701, 751, 704, 705, 706, 707, 757, 709, 758, 741, 712, 759,
        ];
        const THEATRICAL: &[u32] = &[
            700, 701, 703, 704, 705, 706, 707, 708, 709, 710, 741, 712, 713,
        ];
        let mut listed: Vec<(u32, u32, u64, &[u32])> = vec![
            (0, 256, 620_000_000, &[203, 204, 204, 204, 201, 202]),
            (1, 309, 1_550_000_000, &[700, 701]),
            (2, 601, 3_010_000_000, &[704]),
            (3, 1202, 6_040_000_000, &[704, 705]),
            (4, 1161, 5_850_000_000, &[705, 706]),
            (5, 968, 4_900_000_000, &[708, 709]),
            (6, 961, 4_850_000_000, &[709, 710]),
            (7, 967, 4_870_000_000, &[710, 741]),
            (8, 6968, 34_950_000_000, SPECIAL),
            (9, 6528, 32_860_000_000, THEATRICAL),
        ];
        // Each clip on its own as well.
        let clips: &[(u32, u32)] = &[
            (700, 222),
            (703, 872),
            (704, 601),
            (705, 601),
            (706, 559),
            (707, 566),
            (708, 413),
            (750, 282),
            (751, 1083),
            (758, 490),
            (759, 533),
            (757, 484),
            (709, 554),
            (710, 406),
            (712, 562),
            (713, 519),
            (741, 560),
        ];
        let singles: Vec<[u32; 1]> = clips.iter().map(|&(clip, _)| [clip]).collect();
        for (i, (&(_, secs), single)) in clips.iter().zip(&singles).enumerate() {
            listed.push((10 + i as u32, secs, u64::from(secs) * 5_000_000, single));
        }
        let titles = blu_ray(&listed);
        assert_eq!(
            classify(&titles).kind,
            DiscKind::Movie {
                main: 8,
                alternates: vec![9],
            }
        );

        // Without the clips to go by, as before, it is the six episodes.
        let blind: Vec<TitleFacts> = titles
            .into_iter()
            .map(|t| TitleFacts { clips: None, ..t })
            .collect();
        assert!(matches!(classify(&blind).kind, DiscKind::Tv { .. }));
    }

    /// A TV Blu-ray: four episodes, each its own clip, and a playlist of all
    /// four that runs over an hour. The episodes are what is on it.
    #[test]
    fn a_tv_blu_rays_episodes_are_not_pieces_of_its_play_all() {
        let mut titles = blu_ray(&[
            (0, 1320, 4_000_000_000, &[1]),
            (1, 1330, 4_100_000_000, &[2]),
            (2, 1310, 3_900_000_000, &[3]),
            (3, 1325, 4_050_000_000, &[4]),
            (4, 5285, 16_050_000_000, &[1, 2, 3, 4]),
        ]);
        let episodes = |titles: &[TitleFacts]| match classify(titles).kind {
            DiscKind::Tv { episodes, .. } => episodes,
            other => panic!("not TV: {other:?}"),
        };
        assert_eq!(episodes(&titles), [0, 1, 2, 3]);

        // Its "play all" a little longer than the episodes added up (a
        // logo before each), so not caught by length: the clips change
        // nothing from what the lengths alone say.
        titles[4].duration_secs = 5400;
        let blind: Vec<TitleFacts> = titles
            .iter()
            .cloned()
            .map(|t| TitleFacts { clips: None, ..t })
            .collect();
        assert_eq!(classify(&titles), classify(&blind));
    }

    /// A TV Blu-ray whose episodes each start with the same logo clip, with
    /// one episode's main clip listed on its own as well, and a "play all"
    /// longer than the episodes added up. Nothing in that is a piece of a
    /// film: the clips change nothing from what the lengths alone say.
    #[test]
    fn a_tv_blu_rays_shared_intro_does_not_make_its_episodes_pieces() {
        let titles = blu_ray(&[
            (0, 1340, 4_050_000_000, &[9, 1]),
            (1, 1350, 4_150_000_000, &[9, 2]),
            (2, 1330, 3_950_000_000, &[9, 3]),
            (3, 1345, 4_100_000_000, &[9, 4]),
            (4, 1320, 4_000_000_000, &[1]),
            (5, 5500, 16_250_000_000, &[9, 1, 9, 2, 9, 3, 9, 4]),
        ]);
        let blind: Vec<TitleFacts> = titles
            .iter()
            .cloned()
            .map(|t| TitleFacts { clips: None, ..t })
            .collect();
        assert_eq!(classify(&titles), classify(&blind));
        assert!(!matches!(classify(&titles).kind, DiscKind::Movie { .. }));
    }

    /// TV Blu-ray layouts whose "play all" is not just its episodes end to
    /// end: shared openings and endings, a logo of its own, an episode over
    /// an hour, two of them. Each comes out as the lengths alone say, with
    /// one "play all" and with two (which look like two cuts of a film).
    #[test]
    fn tv_blu_ray_layouts_are_read_as_without_the_clips() {
        const G: u64 = 1_000_000_000;
        type Layout = Vec<(u32, u32, u64, &'static [u32])>;
        let layouts: Vec<(&str, Layout)> = vec![
            (
                "an opening in all but the first, play all opens once",
                vec![
                    (0, 1320, 4 * G, &[1]),
                    (1, 1330, 41 * G / 10, &[9, 2]),
                    (2, 1310, 39 * G / 10, &[9, 3]),
                    (3, 1325, 405 * G / 100, &[9, 4]),
                    (4, 5300, 161 * G / 10, &[1, 9, 2, 9, 3, 9, 4]),
                    (5, 300, G, &[50]),
                    (6, 420, 13 * G / 10, &[51]),
                ],
            ),
            (
                "an opening and ending each, the last with its own ending",
                vec![
                    (0, 1420, 41 * G / 10, &[900, 1, 901]),
                    (1, 1430, 41 * G / 10, &[900, 2, 901]),
                    (2, 1410, 4 * G, &[900, 3, 901]),
                    (3, 1425, 41 * G / 10, &[900, 4, 902]),
                    (
                        4,
                        5420,
                        155 * G / 10,
                        &[900, 1, 901, 2, 901, 3, 901, 4, 902],
                    ),
                ],
            ),
            (
                "an opening in every one and a bumper in two",
                vec![
                    (0, 1340, 4 * G, &[9, 1, 8]),
                    (1, 1350, 41 * G / 10, &[9, 2, 8]),
                    (2, 1330, 39 * G / 10, &[9, 3]),
                    (3, 1345, 405 * G / 100, &[9, 4]),
                    (4, 5400, 162 * G / 10, &[9, 1, 8, 2, 8, 3, 4]),
                ],
            ),
            (
                "a play all with a logo of its own",
                vec![
                    (0, 1320, 4 * G, &[1]),
                    (1, 1330, 41 * G / 10, &[2]),
                    (2, 1310, 39 * G / 10, &[3]),
                    (3, 1325, 405 * G / 100, &[4]),
                    (4, 5305, 161 * G / 10, &[50, 1, 2, 3, 4]),
                ],
            ),
            (
                "an episode over an hour",
                vec![
                    (0, 3900, 12 * G, &[1]),
                    (1, 2650, 8 * G, &[2]),
                    (2, 2640, 8 * G, &[3]),
                    (3, 2660, 8 * G, &[4]),
                    (4, 11900, 36 * G, &[50, 1, 2, 3, 4]),
                ],
            ),
            (
                "one ending for the play all, after the last",
                vec![
                    (0, 1320, 4 * G, &[1, 201]),
                    (1, 1330, 41 * G / 10, &[2, 202]),
                    (2, 1310, 39 * G / 10, &[3, 203]),
                    (3, 1325, 405 * G / 100, &[4, 204]),
                    (4, 5100, 16 * G, &[1, 2, 3, 4, 204]),
                ],
            ),
            (
                "broadcast and longer versions of each episode",
                vec![
                    (0, 4600, 14 * G, &[1, 2, 3]),
                    (1, 5000, 15 * G, &[1, 21, 2, 3]),
                    (2, 4620, 14 * G, &[4, 5, 6]),
                    (3, 5050, 15 * G, &[4, 51, 5, 6]),
                    (4, 900, 3 * G, &[70]),
                ],
            ),
        ];
        let blind = |titles: &[TitleFacts]| -> Vec<TitleFacts> {
            titles
                .iter()
                .cloned()
                .map(|t| TitleFacts { clips: None, ..t })
                .collect()
        };
        for (name, layout) in layouts {
            let one = blu_ray(&layout);
            assert_eq!(classify(&one), classify(&blind(&one)), "{name}");
            // A second "play all": the longest again, as a title of its own.
            let mut two = layout.clone();
            let &(_, secs, size, clips) = layout.iter().max_by_key(|t| t.1).unwrap();
            two.push((20, secs + 40, size + G / 10, clips));
            let two = blu_ray(&two);
            assert_eq!(
                classify(&two),
                classify(&blind(&two)),
                "{name}, two play alls"
            );
        }
    }

    /// Short titles overlapping as runs of one long title, with no second
    /// cut of it beside: too little to go on, so nothing changes. Nor does
    /// another film on the disc, which plays none of the same clips, count
    /// as a second cut.
    #[test]
    fn overlapping_pieces_need_two_cuts_of_the_film() {
        const FILM: &[u32] = &[
            700, 701, 703, 704, 705, 706, 707, 708, 709, 710, 741, 712, 713,
        ];
        let mut listed: Vec<(u32, u32, u64, &[u32])> = vec![
            (0, 6528, 32_860_000_000, FILM),
            (1, 1202, 6_040_000_000, &[704, 705]),
            (2, 1161, 5_850_000_000, &[705, 706]),
            (3, 968, 4_900_000_000, &[708, 709]),
            (4, 961, 4_850_000_000, &[709, 710]),
            (5, 967, 4_870_000_000, &[710, 741]),
        ];
        let blind = |titles: &[TitleFacts]| -> Vec<TitleFacts> {
            titles
                .iter()
                .cloned()
                .map(|t| TitleFacts { clips: None, ..t })
                .collect()
        };
        let one = blu_ray(&listed);
        assert_eq!(classify(&one), classify(&blind(&one)));

        listed.push((6, 6100, 30_000_000_000, &[800, 801, 802, 803]));
        let other_film = blu_ray(&listed);
        assert_eq!(classify(&other_film), classify(&blind(&other_film)));
    }

    /// The Matrix on Blu-ray (UK), as MakeMKV listed it on 2026-12-17: the
    /// film, the film again small inside a commentary, and featurettes, two
    /// of them about 42 minutes long.
    #[test]
    fn a_film_with_two_featurettes_of_one_length_is_not_tv() {
        let listed: &[(u32, u32, u64)] = &[
            (0, 8177, 28_443_199_488),
            (1, 8177, 28_443_199_488),
            (2, 2504, 2_816_772_096),
            (3, 330, 177_592_320),
            (4, 7370, 4_192_321_536),
            (5, 7370, 4_192_321_536),
            (6, 2578, 2_143_236_096),
            (7, 2578, 2_143_236_096),
            (8, 1103, 619_315_200),
            (9, 1062, 573_616_128),
            (10, 1062, 573_616_128),
            (11, 226, 182_304_768),
            (12, 8177, 28_443_199_488),
            (13, 348, 285_241_344),
            (14, 195, 162_834_432),
            (15, 1550, 1_293_625_344),
            (16, 199, 163_792_896),
            (17, 156, 129_982_464),
            (18, 189, 155_529_216),
            (19, 147, 119_949_312),
            (20, 125, 71_122_944),
            (21, 375, 189_978_624),
            (22, 687, 383_637_504),
        ];
        let titles: Vec<TitleFacts> = listed
            .iter()
            .map(|&(id, duration_secs, size)| TitleFacts {
                id,
                duration_secs,
                size_bytes: Some(size),
                segments_map: None,
                clips: None,
                order: id,
            })
            .collect();
        assert_eq!(
            classify(&titles).kind,
            DiscKind::Movie {
                main: 0,
                alternates: Vec::new(),
            }
        );
    }

    #[test]
    fn episodes_stay_tv_beside_a_long_title_recorded_like_them() {
        // Three episodes, and all three in a row twice over with different
        // recaps, which the sum of their lengths does not give away.
        let c = classify(&titles(&[44.0, 43.0, 45.0, 140.0, 137.0]));
        assert!(matches!(c.kind, DiscKind::Tv { ref episodes, .. } if episodes == &[0, 1, 2]));
    }

    #[test]
    fn two_episodes_stay_tv_beside_long_titles_recorded_like_them() {
        // Only two episodes, so a long title holds more than both: it is
        // still recorded as they are, and no film.
        let c = classify(&titles(&[44.0, 45.0, 140.0, 137.0]));
        assert!(matches!(c.kind, DiscKind::Tv { ref episodes, .. } if episodes == &[0, 1]));
        // Two episodes, a double episode and a feature-length special.
        let c = classify(&titles(&[22.0, 22.5, 44.0, 80.0]));
        assert_eq!(
            c.kind,
            DiscKind::Tv {
                episodes: vec![0, 1, 2],
                doubles: vec![2],
                long: vec![],
            }
        );
    }

    #[test]
    fn a_film_far_longer_than_its_featurettes_is_a_film_however_many_there_are() {
        // The film is twice the length of anything else, and three
        // featurettes of one length sit beside it at a fraction of its size.
        let mut t = titles(&[136.0, 42.0, 41.0, 43.0]);
        t[0].size_bytes = Some(28_000_000_000);
        for featurette in &mut t[1..] {
            featurette.size_bytes = Some(2_000_000_000);
        }
        assert_eq!(
            classify(&t).kind,
            DiscKind::Movie {
                main: 0,
                alternates: vec![]
            }
        );
    }

    #[test]
    fn a_cut_whose_size_was_not_reported_is_still_a_cut() {
        let mut t = titles(&[136.0, 131.0]);
        t[0].size_bytes = Some(0);
        assert_eq!(
            classify(&t).kind,
            DiscKind::Movie {
                main: 0,
                alternates: vec![1]
            }
        );
    }

    #[test]
    fn film_with_short_extras() {
        let c = classify(&titles(&[93.0, 12.5, 8.0, 3.0]));
        assert_eq!(
            c.kind,
            DiscKind::Movie {
                main: 0,
                alternates: vec![]
            }
        );
        assert_eq!(
            c.dropped,
            vec![
                (1, DropReason::Extra),
                (2, DropReason::Extra),
                (3, DropReason::Extra)
            ]
        );
    }

    #[test]
    fn single_title_film() {
        let c = classify(&titles(&[101.0]));
        assert_eq!(
            c.kind,
            DiscKind::Movie {
                main: 0,
                alternates: vec![]
            }
        );
        assert!(c.dropped.is_empty());
    }

    #[test]
    fn film_with_two_long_featurettes_is_still_a_film() {
        let c = classify(&titles(&[120.0, 25.0, 24.0]));
        assert!(matches!(c.kind, DiscKind::Movie { main: 0, .. }));
    }

    #[test]
    fn four_episodes() {
        let c = classify(&titles(&[44.0, 43.5, 45.0, 44.2]));
        assert_eq!(
            c.kind,
            DiscKind::Tv {
                episodes: vec![0, 1, 2, 3],
                doubles: vec![],
                long: vec![],
            }
        );
    }

    #[test]
    fn episodes_with_play_all_title() {
        // Title 0 is exactly the four episodes joined.
        let mut t = titles(&[0.0, 22.0, 21.5, 22.5, 22.0]);
        t[0].duration_secs = t[1..].iter().map(|x| x.duration_secs).sum();
        let c = classify(&t);
        assert_eq!(
            c.kind,
            DiscKind::Tv {
                episodes: vec![1, 2, 3, 4],
                doubles: vec![],
                long: vec![],
            }
        );
        assert_eq!(c.dropped, vec![(0, DropReason::PlayAll)]);
    }

    #[test]
    fn episodes_follow_disc_order_not_id_order() {
        let mut t = titles(&[44.0, 43.0, 45.0]);
        t[0].order = 3;
        t[1].order = 1;
        t[2].order = 2;
        let c = classify(&t);
        assert_eq!(
            c.kind,
            DiscKind::Tv {
                episodes: vec![1, 2, 0],
                doubles: vec![],
                long: vec![],
            }
        );
    }

    #[test]
    fn feature_length_title_beside_episodes_is_not_guessed() {
        // Over an hour and twice the next title, but three episode-length
        // titles sit beside it: a film with featurettes, or a long pilot?
        let c = classify(&titles(&[95.0, 44.0, 43.2, 45.5]));
        assert_eq!(c.kind, DiscKind::Unknown);
    }

    #[test]
    fn double_length_episode_is_kept_and_marked() {
        let c = classify(&titles(&[53.5, 26.0, 25.0, 27.2]));
        assert_eq!(
            c.kind,
            DiscKind::Tv {
                episodes: vec![0, 1, 2, 3],
                doubles: vec![0],
                long: vec![],
            }
        );
        let c = classify(&titles(&[88.0, 44.0, 43.2, 45.5]));
        assert_eq!(
            c.kind,
            DiscKind::Tv {
                episodes: vec![0, 1, 2, 3],
                doubles: vec![0],
                long: vec![],
            }
        );
    }

    #[test]
    fn episodes_with_short_extras() {
        let c = classify(&titles(&[44.0, 43.0, 45.0, 4.0, 2.5]));
        assert_eq!(
            c.kind,
            DiscKind::Tv {
                episodes: vec![0, 1, 2],
                doubles: vec![],
                long: vec![],
            }
        );
        assert_eq!(
            c.dropped,
            vec![(3, DropReason::Extra), (4, DropReason::Extra)]
        );
    }

    #[test]
    fn equal_segment_maps_alone_do_not_make_duplicates() {
        // Seen on a real disc: four different trailers, all with map "1-2".
        let mut t = titles(&[2.3, 2.7, 2.5, 2.1]);
        for title in &mut t {
            title.segments_map = Some("1-2".into());
        }
        let c = classify(&t);
        assert!(c.dropped.iter().all(|(_, r)| *r != DropReason::Duplicate));
    }

    #[test]
    fn differing_segment_maps_rule_out_a_duplicate() {
        let mut t = titles(&[95.0, 95.0]);
        t[1].size_bytes = t[0].size_bytes;
        t[0].segments_map = Some("1-20".into());
        t[1].segments_map = Some("21-40".into());
        let c = classify(&t);
        assert!(c.dropped.is_empty());
        assert_eq!(
            c.kind,
            DiscKind::Movie {
                main: 0,
                alternates: vec![1]
            }
        );
    }

    #[test]
    fn duplicates_by_length_and_size() {
        let mut t = titles(&[95.0, 95.0]);
        t[1].size_bytes = t[0].size_bytes;
        let c = classify(&t);
        assert_eq!(c.dropped, vec![(1, DropReason::Duplicate)]);
        assert!(matches!(c.kind, DiscKind::Movie { main: 0, .. }));
    }

    #[test]
    fn two_cuts_of_a_film_are_alternates() {
        // Same length, clearly different size: widescreen and fullscreen.
        let c = classify(&titles(&[98.0, 98.0, 6.0]));
        assert_eq!(
            c.kind,
            DiscKind::Movie {
                main: 0,
                alternates: vec![1]
            }
        );
        // Theatrical and extended.
        let c = classify(&titles(&[112.0, 128.0]));
        assert_eq!(
            c.kind,
            DiscKind::Movie {
                main: 1,
                alternates: vec![0]
            }
        );
    }

    #[test]
    fn decoy_titles_are_not_guessed() {
        let c = classify(&titles(&[100.0, 100.1, 100.2, 100.3, 100.4, 100.5]));
        assert_eq!(c.kind, DiscKind::Unknown);
    }

    #[test]
    fn nothing_usable() {
        assert_eq!(classify(&[]).kind, DiscKind::Unknown);
        assert_eq!(classify(&titles(&[5.0, 3.0])).kind, DiscKind::Unknown);
        assert_eq!(classify(&titles(&[40.0])).kind, DiscKind::Unknown);
    }

    #[test]
    fn extras_that_happen_to_add_up_are_not_play_all() {
        // 30 + 62 = 92 minutes exactly would be suspicious; real extras are off
        // by far more than the few-second tolerance.
        let c = classify(&titles(&[92.0, 30.3, 61.2]));
        assert!(c.dropped.iter().all(|(_, r)| *r != DropReason::PlayAll));
    }

    #[test]
    fn a_special_editions_extras_adding_up_to_the_film_do_not_make_it_play_all() {
        // A twelve-extra disc where 2 + 4.5 + 7 + 11.5 + 25 + 70 minutes
        // happen to come to the film's 120 exactly.
        let c = classify(&titles(&[
            120.0, 70.0, 25.0, 11.5, 7.0, 4.5, 2.0, 3.0, 5.5, 9.0, 14.0, 18.0, 6.0,
        ]));
        assert!(
            matches!(c.kind, DiscKind::Movie { main: 0, .. }),
            "{:?}",
            c.kind
        );
        assert!(c.dropped.iter().all(|(_, r)| *r != DropReason::PlayAll));
    }

    #[test]
    fn a_long_pilot_beside_episodes_is_kept_as_an_episode() {
        // The first disc of a series: a 62-minute pilot, two 45-minute
        // episodes and two short bonus features.
        let c = classify(&titles(&[62.2, 45.1, 43.2, 12.2, 5.0]));
        assert_eq!(
            c.kind,
            DiscKind::Tv {
                episodes: vec![0, 1, 2],
                doubles: vec![],
                long: vec![0],
            }
        );
        assert_eq!(
            c.dropped,
            vec![(3, DropReason::Extra), (4, DropReason::Extra)]
        );
    }
}
