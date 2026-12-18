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
                order: i as u32,
            })
            .collect()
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
