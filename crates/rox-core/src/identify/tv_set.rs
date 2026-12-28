//! Place several discs of one series together.
//!
//! One disc of four 45-minute episodes fits almost anywhere in a series, so
//! on its own it cannot be placed. The discs of a season, taken together,
//! often fit in one way only: they run back to back in some order, and a
//! long first episode or a short last one fixes where.
//!
//! Every way the discs can be laid end to end over the series is found, each
//! title falling on an episode whose listed running time matches. A run of
//! discs that starts a season may carry on from its end into the next, as a
//! box set does; one that starts part-way through a season stays within it,
//! or three discs of one season could as well be the tail of another and
//! the head of the next. Several ways found means a person must say.
//!
//! One way found is still not enough by itself: a disc that is not there
//! leaves a gap the lengths cannot see, so with disc 2 missing, disc 3 fits
//! straight after disc 1. The discs are only filed when the run is pinned at
//! both ends, starting at a season's first episode or straight after one in
//! the library and ending at the season's last or straight before one in the
//! library, or when a person has given every disc its number. A disc that
//! fits with none of the others is left out, so it does not hold them back.
//!
//! Episodes all of one length fit everywhere, so lengths never place those.
//! What does is the season and disc number printed on each disc, when a
//! label or a person gives them: disc 1 starts its season, and disc 3
//! follows disc 2.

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
    /// Which disc of its season it is, when the label or a person has said.
    pub number: Option<u32>,
    /// The disc's first episode, when that is known.
    pub first_episode: Option<u32>,
}

/// Where one disc sits.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedDisc {
    pub season: u32,
    /// The disc's titles and their episodes.
    pub assignments: Vec<EpisodeAssignment>,
}

/// One way of laying the discs over the series.
#[derive(Debug, Clone, PartialEq)]
pub struct Arrangement {
    /// Each disc's place, in the order the discs were given (not the order
    /// they fall in the series).
    pub discs: Vec<PlacedDisc>,
    /// How far the titles' lengths are from the listing, all told: smaller
    /// is a closer fit.
    pub error: f32,
    /// Whether nothing can be missing before the run or after it: it starts
    /// at its season's first episode, straight after an episode in the
    /// library or with a disc whose first episode was given, and it ends
    /// likewise at the season's last, before one in the library or with
    /// such a disc.
    pub pinned: bool,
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

/// The ways a set fits, after leaving out a disc that fits with none of
/// the others.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Placement {
    /// The disc left out, when the whole set fitted nowhere and it was the
    /// one disc without which the rest fit.
    pub left_out: Option<usize>,
    /// The arrangements of the discs kept, each in the order the discs were
    /// given with the one left out skipped.
    pub found: Arrangements,
}

impl Placement {
    /// The arrangement to file without asking: the only one, pinned at both
    /// ends unless `numbered` says a person gave every disc kept its number.
    pub fn settled(&self, numbered: bool) -> Option<&Arrangement> {
        self.found.only().filter(|only| numbered || only.pinned)
    }

    /// Which of the discs given the arrangements' discs are, in order.
    pub fn kept(&self, given: usize) -> impl Iterator<Item = usize> + '_ {
        (0..given).filter(move |index| Some(*index) != self.left_out)
    }
}

/// [`arrange`], and when the whole set fits nowhere, the set again with each
/// of its first `may_leave_out` discs left out in turn. When exactly one of
/// those lets the rest fit, that disc is the stray and is left out.
pub fn place(
    seasons: &[Season],
    discs: &[SetDisc<'_>],
    may_leave_out: usize,
    taken: &(dyn Fn(u32, u32) -> bool + Sync),
) -> Placement {
    let whole = arrange(seasons, discs, taken);
    if !whole.found.is_empty() || !whole.complete || discs.len() < 2 {
        return Placement {
            left_out: None,
            found: whole,
        };
    }
    let mut fits = (0..may_leave_out.min(discs.len())).filter_map(|left_out| {
        let rest: Vec<SetDisc<'_>> = discs
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != left_out)
            .map(|(_, disc)| disc.clone())
            .collect();
        let found = arrange(seasons, &rest, taken);
        // Cut short, it may have fitted: that is not a stray found.
        (!found.found.is_empty() || !found.complete).then_some((left_out, found))
    });
    match (fits.next(), fits.next()) {
        (Some((left_out, found)), None) => Placement {
            left_out: Some(left_out),
            found,
        },
        // No single disc is to blame, or more than one could be.
        _ => Placement {
            left_out: None,
            found: whole,
        },
    }
}

/// Every way to lay `discs` end to end over `seasons` (specials are left
/// out). `taken` says whether an episode (season, number) is already in the
/// library; no title is placed on one that is.
pub fn arrange(
    seasons: &[Season],
    discs: &[SetDisc<'_>],
    taken: &(dyn Fn(u32, u32) -> bool + Sync),
) -> Arrangements {
    let mut regular: Vec<&Season> = seasons.iter().filter(|s| s.number > 0).collect();
    regular.sort_by_key(|s| s.number);
    let mut search = Search {
        seasons: &regular,
        discs,
        taken,
        found: Vec::new(),
        steps: 0,
        from_the_start: false,
    };
    if discs.is_empty() || discs.iter().any(|d| d.titles.is_empty()) {
        return Arrangements {
            found: Vec::new(),
            complete: true,
        };
    }
    for (index, season) in regular.iter().enumerate() {
        for start in 1..=last_episode(season) {
            let mut placed = vec![None; discs.len()];
            search.from_the_start = start == 1;
            search.extend(index, start, None, Pins::default(), &mut placed);
        }
    }
    let complete = search.found.len() < MAX_ARRANGEMENTS && search.steps < MAX_STEPS;
    let mut found = search.found;
    found.sort_by(|a, b| a.error.total_cmp(&b.error));
    Arrangements { found, complete }
}

fn last_episode(season: &Season) -> u32 {
    season.episodes.iter().map(|e| e.number).max().unwrap_or(0)
}

struct Search<'a> {
    /// Regular seasons in order.
    seasons: &'a [&'a Season],
    discs: &'a [SetDisc<'a>],
    taken: &'a (dyn Fn(u32, u32) -> bool + Sync),
    found: Vec<Arrangement>,
    steps: u32,
    /// Whether the run being built began at a season's first episode.
    from_the_start: bool,
}

/// What holds the run being built in place.
#[derive(Debug, Clone, Copy, Default)]
struct Pins {
    /// Nothing can be missing before its first disc.
    start: bool,
    /// The disc placed last was given its first episode.
    last_given: bool,
}

impl Search<'_> {
    /// Put each disc not yet placed at episode `next` of season `at` in
    /// turn, and carry on from where it ends. `before` is the disc number of
    /// the disc just placed (`None` at the start of the run, `Some(None)`
    /// for a disc with no number).
    fn extend(
        &mut self,
        mut at: usize,
        mut next: u32,
        before: Option<Option<u32>>,
        pins: Pins,
        placed: &mut Vec<Option<PlacedDisc>>,
    ) {
        if placed.iter().all(Option::is_some) {
            let discs: Vec<PlacedDisc> = placed.iter().flatten().cloned().collect();
            let error = discs
                .iter()
                .flat_map(|d| &d.assignments)
                .filter_map(|a| a.runtime_delta_mins)
                .map(|delta| delta * delta)
                .sum();
            let season = self.seasons[at];
            let end =
                pins.last_given || next > last_episode(season) || (self.taken)(season.number, next);
            self.found.push(Arrangement {
                discs,
                error,
                pinned: pins.start && end,
            });
            return;
        }
        // A run that began a season and ends it exactly carries on into the
        // next.
        if next > last_episode(self.seasons[at]) {
            at += 1;
            next = 1;
            if !self.from_the_start || at >= self.seasons.len() {
                return;
            }
        }
        let season = self.seasons[at];
        for index in 0..self.discs.len() {
            if self.found.len() >= MAX_ARRANGEMENTS || self.steps >= MAX_STEPS {
                return;
            }
            let disc = &self.discs[index];
            if placed[index].is_some()
                || disc.first_episode.is_some_and(|first| first != next)
                || disc.season.is_some_and(|stated| stated != season.number)
                || !number_allows(disc.number, next, before)
            {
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
            let given = disc.first_episode.is_some();
            let start = if before.is_none() {
                given || next == 1 || (self.taken)(season.number, next - 1)
            } else {
                pins.start
            };
            placed[index] = Some(PlacedDisc {
                season: season.number,
                assignments,
            });
            let pins = Pins {
                start,
                last_given: given,
            };
            self.extend(at, end, Some(disc.number), pins, placed);
            placed[index] = None;
        }
    }
}

/// Whether a disc with this number may start at episode `next`, after a disc
/// numbered `before`. Disc 1 starts its season and no other disc does; a
/// numbered disc straight after another follows it in number.
fn number_allows(number: Option<u32>, next: u32, before: Option<Option<u32>>) -> bool {
    match number {
        None => true,
        Some(1) => next == 1,
        Some(number) => next != 1 && before.flatten().is_none_or(|b| number == b + 1),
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
            number: None,
            first_episode: None,
        }
    }

    fn firsts(arrangement: &Arrangement) -> Vec<u32> {
        arrangement
            .discs
            .iter()
            .map(|d| d.assignments[0].episode)
            .collect()
    }

    /// The season every disc of an arrangement is in, which must be one.
    fn season_of(arrangement: &Arrangement) -> u32 {
        let season = arrangement.discs[0].season;
        assert!(arrangement.discs.iter().all(|d| d.season == season));
        season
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
        assert!(only.pinned, "the whole season, first to last");
        assert_eq!(season_of(only), 1);
        assert_eq!(firsts(only), [8, 1, 4]);
        assert_eq!(
            only.discs[2]
                .assignments
                .iter()
                .map(|a| a.episode)
                .collect::<Vec<_>>(),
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
        assert_eq!(season_of(&found.found[0]), 1);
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
        assert!(only.pinned, "from the disc said to start at 2 to the end");
        assert_eq!((season_of(only), firsts(only)), (1, vec![2, 4, 8]));
    }

    #[test]
    fn episodes_already_in_the_library_are_not_used_again() {
        let second = titles(&SECOND);
        let free = arrange(&mr_robot(), &[disc(&second)], &|_, _| false);
        assert!(
            free.found
                .iter()
                .any(|a| season_of(a) == 1 && firsts(a) == [2])
        );
        // With season 1's first three episodes filed, nothing lands on them.
        let found = arrange(&mr_robot(), &[disc(&second)], &|season, episode| {
            season == 1 && episode <= 3
        });
        assert!(
            found
                .found
                .iter()
                .any(|a| season_of(a) == 1 && firsts(a) == [4])
        );
        assert!(
            found
                .found
                .iter()
                .all(|a| season_of(a) != 1 || firsts(a)[0] >= 4)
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
        assert!(found.found.iter().all(|a| a.discs[0].season == 2));
        // The other disc can come before it or after, so it is not settled.
        assert_eq!(found.found.len(), 2);
        let double = &found
            .found
            .iter()
            .find(|a| a.discs[0].assignments[0].episode == 1 && a.discs[1].season == 2)
            .unwrap()
            .discs[0]
            .assignments;
        assert_eq!((double[0].last_episode, double[1].episode), (Some(2), 3));
    }

    /// A sitcom: two seasons of 24 episodes, all 22 minutes.
    fn sitcom() -> Vec<Season> {
        vec![season(1, &[22; 24]), season(2, &[22; 24])]
    }

    fn numbered<'a>(titles: &'a [EpisodeTitle], season: u32, number: u32) -> SetDisc<'a> {
        SetDisc {
            season: Some(season),
            number: Some(number),
            ..disc(titles)
        }
    }

    #[test]
    fn the_season_and_disc_number_place_discs_whose_episodes_are_all_one_length() {
        let (a, b, c) = (titles(&[1270; 8]), titles(&[1265; 8]), titles(&[1268; 8]));
        // Given out of order; disc 1 starts the season and the rest follow.
        let found = arrange(
            &sitcom(),
            &[numbered(&c, 2, 3), numbered(&a, 2, 1), numbered(&b, 2, 2)],
            &|_, _| false,
        );
        let only = found.only().expect("one arrangement");
        assert_eq!((season_of(only), firsts(only)), (2, vec![17, 1, 9]));

        // Disc 1 alone is placed, though only its number says nothing
        // follows it straight on; disc 2 alone is not, with nothing to
        // follow on from.
        let found = arrange(&sitcom(), &[numbered(&a, 1, 1)], &|_, _| false);
        let only = found.only().expect("one arrangement");
        assert_eq!((season_of(only), firsts(only)), (1, vec![1]));
        assert!(!only.pinned);
        let found = arrange(&sitcom(), &[numbered(&b, 1, 2)], &|_, _| false);
        assert!(found.found.len() > 1);
        assert!(found.found.iter().all(|a| firsts(a)[0] > 1));
    }

    #[test]
    fn a_box_set_runs_on_from_one_season_into_the_next() {
        let show = vec![
            season(1, &[60, 45, 45, 45, 45, 52]),
            season(2, &[45, 45, 45, 45, 45, 70]),
        ];
        // Four discs of three, all with the same label.
        let discs = [
            titles(&[2700, 2700, 4200]),
            titles(&[3600, 2700, 2700]),
            titles(&[2700, 2700, 2700]),
            titles(&[2700, 2700, 3120]),
        ];
        let set: Vec<SetDisc<'_>> = discs
            .iter()
            .map(|titles| SetDisc {
                frame_rate: Some(24.0),
                ..disc(titles)
            })
            .collect();
        let found = arrange(&show, &set, &|_, _| false);
        let only = found.only().expect("one arrangement");
        let places: Vec<(u32, u32)> = only
            .discs
            .iter()
            .map(|d| (d.season, d.assignments[0].episode))
            .collect();
        assert_eq!(places, [(2, 4), (1, 1), (2, 1), (1, 4)]);
        assert!(only.pinned);
    }

    /// One season of twelve: a long first episode, the rest all 45 minutes.
    fn long_pilot() -> Vec<Season> {
        vec![season(1, &[60, 45, 45, 45, 45, 45, 45, 45, 45, 45, 45, 45])]
    }

    fn at_24(titles: &[EpisodeTitle]) -> SetDisc<'_> {
        SetDisc {
            frame_rate: Some(24.0),
            ..disc(titles)
        }
    }

    #[test]
    fn a_set_missing_a_middle_disc_fits_once_but_is_not_pinned_at_its_end() {
        // Discs 1 and 3 of three; disc 2 (episodes 5 to 8) is not there, so
        // disc 3 fits straight after disc 1, on 5 to 8, which is wrong.
        let first = titles(&[3600, 2700, 2700, 2700]);
        let third = titles(&[2700, 2700, 2700, 2700]);
        let set = [at_24(&third), at_24(&first)];
        let found = arrange(&long_pilot(), &set, &|_, _| false);
        let only = found.only().expect("one arrangement");
        assert_eq!(firsts(only), [5, 1]);
        assert!(!only.pinned, "something may be missing after episode 8");
        let placement = place(&long_pilot(), &set, 2, &|_, _| false);
        assert_eq!(placement.left_out, None);
        assert!(placement.settled(false).is_none());
        // A person's numbers for every disc are taken at their word.
        assert!(placement.settled(true).is_some());

        // With 9 to 12 in the library, nothing can be missing.
        let found = arrange(&long_pilot(), &set, &|_, episode| episode >= 9);
        assert!(found.only().expect("one arrangement").pinned);
    }

    #[test]
    fn a_run_straight_after_the_library_is_pinned_at_its_start() {
        // Episodes 1 to 4 are filed; discs 2 and 3 fill the rest.
        let (second, third) = (titles(&[2700; 4]), titles(&[2700; 4]));
        let set = [at_24(&second), at_24(&third)];
        let found = arrange(&long_pilot(), &set, &|_, episode| episode <= 4);
        // The two could go either way round, but both fill 5 to 12.
        assert_eq!(found.found.len(), 2);
        assert!(found.found.iter().all(|a| a.pinned));
        assert!(found.found.iter().any(|a| firsts(a) == [5, 9]));
        // Disc 2 by itself fits from 5 to 9: straight after the library is
        // not enough when something may come between it and the season's
        // end, nor is reaching the end when something may come before.
        let found = arrange(&long_pilot(), &set[..1], &|_, episode| episode <= 4);
        assert_eq!(found.found.len(), 5);
        assert!(found.found.iter().all(|a| !a.pinned));
    }

    #[test]
    fn a_stray_disc_is_left_out_so_the_rest_of_the_set_is_filed() {
        let (first, second, third) = (titles(&FIRST), titles(&SECOND), titles(&THIRD));
        // A disc of something else entirely: two 90-minute titles.
        let stray = titles(&[5400, 5400]);
        let set = [disc(&second), disc(&stray), disc(&third), disc(&first)];
        assert!(arrange(&mr_robot(), &set, &|_, _| false).found.is_empty());
        let placement = place(&mr_robot(), &set, set.len(), &|_, _| false);
        assert_eq!(placement.left_out, Some(1));
        assert_eq!(placement.kept(set.len()).collect::<Vec<_>>(), [0, 2, 3]);
        let settled = placement.settled(false).expect("the rest placed");
        assert_eq!((season_of(settled), firsts(settled)), (1, vec![4, 8, 1]));
    }

    #[test]
    fn no_disc_is_left_out_when_it_could_be_any_of_them() {
        // Two discs that do not fit together, each fitting by itself: both
        // hold only the long first episode.
        let (one, other) = (titles(&[3600]), titles(&[3600]));
        let set = [at_24(&one), at_24(&other)];
        let placement = place(&long_pilot(), &set, set.len(), &|_, _| false);
        assert_eq!(placement.left_out, None);
        assert!(placement.found.found.is_empty());
        // A disc that may not be left out (one a person placed) is not.
        let (third, stray) = (titles(&THIRD), titles(&[5400, 5400]));
        let set = [disc(&stray), disc(&third)];
        let placement = place(&mr_robot(), &set, 1, &|_, _| false);
        assert_eq!(placement.left_out, Some(0));
        assert!(placement.settled(false).is_none(), "one disc fits anywhere");
    }
}
