//! Place several discs of one series together.
//!
//! One disc of four 45-minute episodes fits almost anywhere in a series, so
//! on its own it cannot be placed. The discs of a season, taken together,
//! often fit in one way only: they run back to back in some order, and a
//! long first episode or a short last one fixes where.
//!
//! Every way the discs can be laid end to end over one season is found, each
//! title falling on an episode whose listed running time matches. One way
//! found means the discs are placed; several means a person must say.

use super::tmdb::Season;
use super::tv::{EpisodeAssignment, EpisodeTitle, episodes_in, place_titles};

/// No more arrangements than this are collected: two already mean the discs
/// cannot be placed without a person.
pub const MAX_ARRANGEMENTS: usize = 24;
/// Placements tried before giving up on a set too alike to tell apart.
const MAX_STEPS: u32 = 200_000;

/// One disc of the set.
#[derive(Debug, Clone)]
pub struct SetDisc<'a> {
    /// Episode titles in disc order.
    pub titles: &'a [EpisodeTitle],
    pub frame_rate: Option<f64>,
    /// The season, when the label or a person has said.
    pub season: Option<u32>,
    /// The disc's first episode, when a person has said.
    pub first_episode: Option<u32>,
}

/// One way of laying the discs over a season.
#[derive(Debug, Clone, PartialEq)]
pub struct Arrangement {
    pub season: u32,
    /// Each disc's titles and their episodes, in the order the discs were
    /// given (not the order they fall in the season).
    pub discs: Vec<Vec<EpisodeAssignment>>,
    /// How far the titles' lengths are from the listing, all told: smaller
    /// is a closer fit.
    pub error: f32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Arrangements {
    /// Closest fit first.
    pub found: Vec<Arrangement>,
    /// False when the search was cut short, so there may be more.
    pub complete: bool,
}

impl Arrangements {
    /// The arrangement, when there is exactly one.
    pub fn only(&self) -> Option<&Arrangement> {
        match self.found.as_slice() {
            [only] if self.complete => Some(only),
            _ => None,
        }
    }
}

/// Every way to lay `discs` end to end over one of `seasons`. `taken` says
/// whether an episode (season, number) is already in the library; no title
/// is placed on one that is.
pub fn arrange(
    seasons: &[Season],
    discs: &[SetDisc<'_>],
    taken: &(dyn Fn(u32, u32) -> bool + Sync),
) -> Arrangements {
    let mut search = Search {
        discs,
        taken,
        found: Vec::new(),
        steps: 0,
    };
    if discs.is_empty() || discs.iter().any(|d| d.titles.is_empty()) {
        return Arrangements {
            found: Vec::new(),
            complete: true,
        };
    }
    let wanted: u32 = discs
        .iter()
        .map(|d| d.titles.iter().map(episodes_in).sum::<u32>())
        .sum();
    for season in seasons.iter().filter(|s| s.number > 0) {
        if discs
            .iter()
            .any(|d| d.season.is_some_and(|n| n != season.number))
        {
            continue;
        }
        let last = season.episodes.iter().map(|e| e.number).max().unwrap_or(0);
        for start in 1..=(last + 1).saturating_sub(wanted) {
            let mut placed = vec![None; discs.len()];
            search.extend(season, start, &mut placed);
        }
    }
    let complete = search.found.len() < MAX_ARRANGEMENTS && search.steps < MAX_STEPS;
    let mut found = search.found;
    found.sort_by(|a, b| a.error.total_cmp(&b.error));
    Arrangements { found, complete }
}

struct Search<'a> {
    discs: &'a [SetDisc<'a>],
    taken: &'a (dyn Fn(u32, u32) -> bool + Sync),
    found: Vec<Arrangement>,
    steps: u32,
}

impl Search<'_> {
    /// Put each disc not yet placed at episode `next` in turn, and carry on
    /// from where it ends.
    fn extend(
        &mut self,
        season: &Season,
        next: u32,
        placed: &mut Vec<Option<Vec<EpisodeAssignment>>>,
    ) {
        if placed.iter().all(Option::is_some) {
            let discs: Vec<Vec<EpisodeAssignment>> = placed.iter().flatten().cloned().collect();
            let error = discs
                .iter()
                .flatten()
                .filter_map(|a| a.runtime_delta_mins)
                .map(|delta| delta * delta)
                .sum();
            self.found.push(Arrangement {
                season: season.number,
                discs,
                error,
            });
            return;
        }
        for index in 0..self.discs.len() {
            if self.found.len() >= MAX_ARRANGEMENTS || self.steps >= MAX_STEPS {
                return;
            }
            let disc = &self.discs[index];
            if placed[index].is_some() || disc.first_episode.is_some_and(|first| first != next) {
                continue;
            }
            self.steps += 1;
            let Some(assignments) = place_titles(season, disc.titles, disc.frame_rate, next) else {
                continue;
            };
            let filed = assignments.iter().any(|a| {
                (a.episode..=a.last_episode.unwrap_or(a.episode))
                    .any(|number| (self.taken)(season.number, number))
            });
            if filed {
                continue;
            }
            let end = next + disc.titles.iter().map(episodes_in).sum::<u32>();
            placed[index] = Some(assignments);
            self.extend(season, end, placed);
            placed[index] = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tmdb::Episode;
    use super::*;

    fn season(number: u32, runtimes: &[u32]) -> Season {
        Season {
            number,
            episodes: runtimes
                .iter()
                .enumerate()
                .map(|(i, runtime)| Episode {
                    number: i as u32 + 1,
                    name: None,
                    runtime_mins: Some(*runtime),
                })
                .collect(),
        }
    }

    /// Mr. Robot as TMDB lists it.
    fn mr_robot() -> Vec<Season> {
        vec![
            season(1, &[65, 48, 46, 46, 45, 45, 45, 46, 45, 54]),
            season(2, &[41, 42, 64, 66, 52, 50, 49, 47, 49, 43, 48, 48]),
            season(3, &[54, 48, 50, 47, 45, 46, 48, 47, 49, 58]),
            season(4, &[61, 48, 48, 50, 50, 47, 57, 45, 47, 46, 53, 45, 51]),
        ]
    }

    fn titles(secs: &[u32]) -> Vec<EpisodeTitle> {
        secs.iter()
            .enumerate()
            .map(|(i, secs)| EpisodeTitle {
                id: i as u32,
                duration_secs: *secs,
                double: false,
            })
            .collect()
    }

    fn disc(titles: &[EpisodeTitle]) -> SetDisc<'_> {
        SetDisc {
            titles,
            frame_rate: Some(25.0),
            season: None,
            first_episode: None,
        }
    }

    fn firsts(arrangement: &Arrangement) -> Vec<u32> {
        arrangement.discs.iter().map(|d| d[0].episode).collect()
    }

    // The three season 1 DVDs as a UK drive read them, all labelled MR_ROBOT.
    const FIRST: [u32; 3] = [3734, 2706, 2591];
    const SECOND: [u32; 4] = [2590, 2572, 2562, 2582];
    const THIRD: [u32; 3] = [2589, 2821, 3105];

    #[test]
    fn a_seasons_discs_fit_together_in_one_way_whatever_order_they_come_in() {
        let (first, second, third) = (titles(&FIRST), titles(&SECOND), titles(&THIRD));
        let found = arrange(
            &mr_robot(),
            &[disc(&third), disc(&first), disc(&second)],
            &|_, _| false,
        );
        let only = found.only().expect("one arrangement");
        assert_eq!(only.season, 1);
        assert_eq!(firsts(only), [8, 1, 4]);
        assert_eq!(
            only.discs[2].iter().map(|a| a.episode).collect::<Vec<_>>(),
            [4, 5, 6, 7]
        );
    }

    #[test]
    fn one_disc_alone_or_a_set_missing_its_long_pilot_fits_in_several_ways() {
        let (first, second, third) = (titles(&FIRST[1..]), titles(&SECOND), titles(&THIRD));
        assert!(
            arrange(&mr_robot(), &[disc(&second)], &|_, _| false)
                .found
                .len()
                > 1
        );
        let found = arrange(
            &mr_robot(),
            &[disc(&first), disc(&second), disc(&third)],
            &|_, _| false,
        );
        assert!(found.found.len() > 1);
        assert!(found.only().is_none());
        // The closest fit is still the right one, for a person to confirm.
        assert_eq!(found.found[0].season, 1);
        assert_eq!(firsts(&found.found[0]), [2, 4, 8]);
    }

    #[test]
    fn saying_where_one_disc_starts_places_the_rest() {
        let (first, second, third) = (titles(&FIRST[1..]), titles(&SECOND), titles(&THIRD));
        let said = SetDisc {
            season: Some(1),
            first_episode: Some(2),
            ..disc(&first)
        };
        let found = arrange(
            &mr_robot(),
            &[said, disc(&second), disc(&third)],
            &|_, _| false,
        );
        let only = found.only().expect("one arrangement");
        assert_eq!((only.season, firsts(only)), (1, vec![2, 4, 8]));
    }

    #[test]
    fn episodes_already_in_the_library_are_not_used_again() {
        let second = titles(&SECOND);
        let free = arrange(&mr_robot(), &[disc(&second)], &|_, _| false);
        assert!(free.found.iter().any(|a| a.season == 1 && firsts(a) == [2]));
        // With season 1's first three episodes filed, nothing lands on them.
        let found = arrange(&mr_robot(), &[disc(&second)], &|season, episode| {
            season == 1 && episode <= 3
        });
        assert!(
            found
                .found
                .iter()
                .any(|a| a.season == 1 && firsts(a) == [4])
        );
        assert!(
            found
                .found
                .iter()
                .all(|a| a.season != 1 || firsts(a)[0] >= 4)
        );
    }

    #[test]
    fn discs_of_same_length_episodes_are_never_placed_by_length() {
        let sitcom = vec![season(1, &[22; 24]), season(2, &[22; 24])];
        let (a, b, c) = (titles(&[1270; 8]), titles(&[1265; 8]), titles(&[1268; 8]));
        let found = arrange(&sitcom, &[disc(&a), disc(&b), disc(&c)], &|_, _| false);
        assert!(found.found.len() > 1);
        assert!(found.only().is_none());
    }

    #[test]
    fn a_stated_season_is_kept_to_and_a_double_title_takes_two_episodes() {
        let show = vec![season(1, &[45; 6]), season(2, &[45, 45, 45, 45])];
        let mut two = titles(&[5190, 2600]);
        two[0].double = true;
        let one = titles(&[2590]);
        let stated = SetDisc {
            season: Some(2),
            ..disc(&two)
        };
        let found = arrange(&show, &[stated, disc(&one)], &|_, _| false);
        assert!(found.found.iter().all(|a| a.season == 2));
        // Either disc can come first, so it is not settled.
        assert_eq!(found.found.len(), 2);
        let double = &found
            .found
            .iter()
            .find(|a| a.discs[0][0].episode == 1)
            .unwrap()
            .discs[0];
        assert_eq!((double[0].last_episode, double[1].episode), (Some(2), 3));
    }
}
