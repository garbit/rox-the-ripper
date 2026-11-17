//! Turn a disc's volume label (or a folder name) into something searchable.
//!
//! `BRIDGET_JONES_DIARY` → query `bridget jones diary`.
//! `FRIENDS_S2_D1` → query `friends`, season 2, disc 1.
//! `DVD_VIDEO` → generic: nothing to search for.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LabelInfo {
    /// The label as given.
    pub raw: String,
    /// Lower-case search text with disc/season/format clutter removed.
    pub query: String,
    pub season: Option<u32>,
    pub disc: Option<u32>,
    /// A trailing four-digit year, when the label carries one.
    pub year: Option<u32>,
    /// True when the label says nothing about the content (`DVD_VIDEO`).
    pub generic: bool,
}

impl LabelInfo {
    /// The label read with its last word as a season number, when that word
    /// is a small number or a Roman numeral (`BLACK_ADDER_II` → "black
    /// adder", season 2) and the label names no season otherwise. A film's
    /// "II" is part of its title, so this is only one reading of a TV label.
    pub fn trailing_season(&self) -> Option<LabelInfo> {
        if self.season.is_some() {
            return None;
        }
        let (rest, last) = self.query.rsplit_once(' ')?;
        let season = roman(last).or_else(|| last.parse().ok().filter(|n| (1..=30).contains(n)))?;
        Some(LabelInfo {
            query: rest.to_owned(),
            season: Some(season),
            ..self.clone()
        })
    }
}

/// II to XX as a number. A lone "I" is left alone: it is usually a word.
fn roman(word: &str) -> Option<u32> {
    const NUMERALS: &[&str] = &[
        "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii", "xiii", "xiv", "xv",
        "xvi", "xvii", "xviii", "xix", "xx",
    ];
    NUMERALS
        .iter()
        .position(|n| *n == word)
        .map(|i| i as u32 + 2)
}

/// Format and standard markers that are clutter wherever they appear.
const NOISE_ANYWHERE: &[&str] = &[
    "16x9",
    "4x3",
    "ntsc",
    "pal",
    "widescreen",
    "fullscreen",
    "dvd",
    "disc",
    "disk",
];

/// Edition, region and aspect codes that are clutter only at the end of a label,
/// where they cannot be mistaken for part of a title.
const NOISE_TRAILING: &[&str] = &[
    "ws",
    "fs",
    "se",
    "ce",
    "le",
    // Not "us": it ends real titles ("The Last of Us", "Us").
    "uk",
    "usa",
    "eu",
    "aus",
    "r0",
    "r1",
    "r2",
    "r3",
    "r4",
    "r5",
    "r6",
    "special",
    "edition",
    "collectors",
    "unrated",
    "extended",
    "remastered",
    "rental",
    "retail",
];

/// Labels that carry no information once clutter is stripped.
const GENERIC: &[&str] = &[
    "",
    "video",
    "volume",
    "dvdvolume",
    "dvdvideo",
    "untitled",
    "new",
    "mydvd",
    "my",
    "movie",
    "cdrom",
    "no name",
    "unknown",
    "logical volume id",
    "video ts",
];

/// Parse several candidate names and return the first that says something
/// about the content. If none does, the result is generic.
pub fn best_label<'a>(candidates: impl IntoIterator<Item = &'a str>) -> LabelInfo {
    let mut fallback: Option<LabelInfo> = None;
    for candidate in candidates {
        let info = parse_label(candidate);
        if !info.generic {
            return info;
        }
        fallback.get_or_insert(info);
    }
    fallback.unwrap_or_else(|| parse_label(""))
}

pub fn parse_label(raw: &str) -> LabelInfo {
    let mut info = LabelInfo {
        raw: raw.to_owned(),
        ..LabelInfo::default()
    };

    let tokens: Vec<String> = raw
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|t| !t.is_empty())
        .map(str::to_lowercase)
        .collect();

    let mut words: Vec<String> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i].as_str();
        let next_number = tokens.get(i + 1).and_then(|t| t.parse::<u32>().ok());

        // s2d1, s02
        if let Some((season, disc)) = season_disc_code(token) {
            info.season = info.season.or(Some(season));
            if disc.is_some() {
                info.disc = info.disc.or(disc);
            }
            i += 1;
            continue;
        }
        // season 2, season2, series 2
        if let Some(n) = keyword_number(token, &["season", "series"], next_number) {
            info.season = info.season.or(Some(n.value));
            i += n.consumed;
            continue;
        }
        // disc 1, disc1, disk 1, dvd 1, cd1, d1, vol 2, volume 2
        if let Some(n) = keyword_number(
            token,
            &["disc", "disk", "dvd", "cd", "volume", "vol", "d"],
            next_number,
        ) {
            info.disc = info.disc.or(Some(n.value));
            i += n.consumed;
            continue;
        }
        // region 2
        if token == "region" && next_number.is_some() {
            i += 2;
            continue;
        }
        if NOISE_ANYWHERE.contains(&token) {
            i += 1;
            continue;
        }
        words.push(token.to_owned());
        i += 1;
    }

    // Strip trailing clutter, and a trailing year when other words remain.
    while let Some(last) = words.last() {
        // Never the only word: "SE" alone is a title, not clutter.
        if words.len() > 1 && NOISE_TRAILING.contains(&last.as_str()) {
            words.pop();
        } else if words.len() > 1 && info.year.is_none() && is_year(last) {
            info.year = last.parse().ok();
            words.pop();
        } else {
            break;
        }
    }

    info.query = words.join(" ");
    let long_number = info.query.len() > 4 && info.query.chars().all(|c| c.is_ascii_digit());
    info.generic = GENERIC.contains(&info.query.as_str()) || long_number;
    if info.generic {
        info.query.clear();
    }
    info
}

struct KeywordNumber {
    value: u32,
    /// Tokens used: 1 for `disc1`, 2 for `disc 1`.
    consumed: usize,
}

/// Match `<keyword><digits>` in one token, or `<keyword>` followed by a number token.
fn keyword_number(
    token: &str,
    keywords: &[&str],
    next_number: Option<u32>,
) -> Option<KeywordNumber> {
    for keyword in keywords {
        let Some(rest) = token.strip_prefix(keyword) else {
            continue;
        };
        if rest.is_empty() {
            // A bare single letter ("d") or "series" is only a marker when a
            // number follows; otherwise it is an ordinary word.
            if let Some(value) = next_number.filter(|n| *n < 100) {
                return Some(KeywordNumber { value, consumed: 2 });
            }
        } else if rest.len() <= 2 && rest.chars().all(|c| c.is_ascii_digit()) {
            return Some(KeywordNumber {
                value: rest.parse().ok()?,
                consumed: 1,
            });
        }
    }
    None
}

/// Match `s2`, `s02`, `s2d1`, `s02d03`.
fn season_disc_code(token: &str) -> Option<(u32, Option<u32>)> {
    let rest = token.strip_prefix('s')?;
    let (season, disc) = match rest.split_once('d') {
        Some((season, disc)) => (season, Some(disc)),
        None => (rest, None),
    };
    let short_number =
        |s: &str| -> bool { (1..=2).contains(&s.len()) && s.chars().all(|c| c.is_ascii_digit()) };
    if !short_number(season) || !disc.is_none_or(short_number) {
        return None;
    }
    Some((season.parse().ok()?, disc.and_then(|d| d.parse().ok())))
}

/// A plausible release year: not in the future, so `BLADE_RUNNER_2049` keeps
/// its number as part of the title.
fn is_year(token: &str) -> bool {
    token.len() == 4
        && token
            .parse::<u32>()
            .is_ok_and(|y| (1900..=current_year() + 1).contains(&y))
}

fn current_year() -> u32 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    1970 + (secs / 31_556_952) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(raw: &str) -> LabelInfo {
        parse_label(raw)
    }

    #[test]
    fn plain_movie_label() {
        let info = q("BRIDGET_JONES_DIARY");
        assert_eq!(info.query, "bridget jones diary");
        assert_eq!((info.season, info.disc, info.year), (None, None, None));
        assert!(!info.generic);
        assert_eq!(info.raw, "BRIDGET_JONES_DIARY");
    }

    #[test]
    fn season_and_disc_markers() {
        for (label, query, season, disc) in [
            ("FRIENDS_S2_D1", "friends", Some(2), Some(1)),
            ("FRIENDS_S2D1", "friends", Some(2), Some(1)),
            ("THE_OFFICE_SEASON_3_DISC_2", "the office", Some(3), Some(2)),
            ("THE_OFFICE_SEASON3_DISC2", "the office", Some(3), Some(2)),
            ("BLACKADDER_SERIES_2", "blackadder", Some(2), None),
            ("SOPRANOS_S01", "sopranos", Some(1), None),
            ("GLADIATOR_DISC_1", "gladiator", None, Some(1)),
            ("GLADIATOR_D2", "gladiator", None, Some(2)),
            ("PLANET_EARTH_VOL_3", "planet earth", None, Some(3)),
            ("ALIEN_DVD1", "alien", None, Some(1)),
        ] {
            let info = q(label);
            assert_eq!(info.query, query, "{label}");
            assert_eq!(info.season, season, "{label}");
            assert_eq!(info.disc, disc, "{label}");
            assert!(!info.generic, "{label}");
        }
    }

    #[test]
    fn series_without_a_number_is_a_word() {
        let info = q("A_SERIES_OF_UNFORTUNATE_EVENTS");
        assert_eq!(info.query, "a series of unfortunate events");
        assert_eq!(info.season, None);
    }

    #[test]
    fn strips_format_and_edition_clutter() {
        assert_eq!(q("THE_MATRIX_WS").query, "the matrix");
        assert_eq!(q("THE_MATRIX_16X9_NTSC").query, "the matrix");
        assert_eq!(q("AMELIE_PAL_UK").query, "amelie");
        assert_eq!(q("ALIENS_SPECIAL_EDITION").query, "aliens");
        assert_eq!(q("HEAT_REGION_2").query, "heat");
        assert_eq!(q("JAWS_R2").query, "jaws");
    }

    #[test]
    fn clutter_words_inside_a_title_survive() {
        // "us" and "special" are only stripped at the end.
        assert_eq!(q("US_AND_THEM").query, "us and them");
        assert_eq!(q("SPECIAL_AGENT_OSO").query, "special agent oso");
    }

    #[test]
    fn trailing_year_is_a_hint_not_a_word() {
        let info = q("TITANIC_1997_WS");
        assert_eq!(info.query, "titanic");
        assert_eq!(info.year, Some(1997));
    }

    #[test]
    fn numeric_titles_are_kept() {
        for label in ["2012", "1917", "300", "21"] {
            let info = q(label);
            assert_eq!(info.query, label);
            assert_eq!(info.year, None);
            assert!(!info.generic);
        }
        let future = q("BLADE_RUNNER_2049");
        assert_eq!(future.query, "blade runner 2049");
        assert_eq!(future.year, None);
    }

    #[test]
    fn generic_labels() {
        for label in [
            "DVD_VIDEO",
            "DVDVOLUME",
            "DVD",
            "DISC_1",
            "VIDEO_TS",
            "UNTITLED",
            "",
            "___",
            "20040512",
            "LOGICAL_VOLUME_ID",
        ] {
            let info = q(label);
            assert!(info.generic, "{label:?} should be generic");
            assert!(info.query.is_empty(), "{label:?}");
        }
    }

    #[test]
    fn best_label_prefers_the_first_informative_name() {
        assert_eq!(
            best_label(["The Fisher King", "DVD_VIDEO"]).query,
            "the fisher king"
        );
        assert_eq!(best_label(["DVD_VIDEO", "HEAT_1995"]).query, "heat");
        let generic = best_label(["DVD_VIDEO", "DISC_1"]);
        assert!(generic.generic);
        assert_eq!(generic.raw, "DVD_VIDEO");
        assert!(best_label([]).generic);
    }

    #[test]
    fn folder_style_names_work_too() {
        assert_eq!(q("Bridget Jones's Diary").query, "bridget jones's diary");
        assert_eq!(q("the.thing.1982").query, "the thing");
        assert_eq!(q("the.thing.1982").year, Some(1982));
    }

    #[test]
    fn mighty_ducks_keeps_its_d() {
        // "D2" is read as disc 2: a known false positive we accept, because the
        // title still searches correctly.
        let info = q("MIGHTY_DUCKS_D2");
        assert_eq!(info.query, "mighty ducks");
        assert_eq!(info.disc, Some(2));
    }

    #[test]
    fn a_trailing_numeral_can_be_read_as_a_season() {
        let label = parse_label("BLACK_ADDER_II");
        assert_eq!(label.query, "black adder ii");
        let season = label.trailing_season().unwrap();
        assert_eq!(
            (season.query.as_str(), season.season),
            ("black adder", Some(2))
        );

        let numbered = parse_label("RED_DWARF_3").trailing_season().unwrap();
        assert_eq!(
            (numbered.query.as_str(), numbered.season),
            ("red dwarf", Some(3))
        );

        // Nothing to read: one word, a stated season, or an ordinary word.
        assert_eq!(parse_label("ROCKY").trailing_season(), None);
        assert_eq!(parse_label("FRIENDS_S2_D1").trailing_season(), None);
        assert_eq!(parse_label("THE_WIRE").trailing_season(), None);
        assert_eq!(parse_label("STAR_TREK_I").trailing_season(), None);
    }

    #[test]
    fn words_that_end_real_titles_are_kept() {
        assert_eq!(parse_label("THE_LAST_OF_US").query, "the last of us");
        assert_eq!(parse_label("US").query, "us");
        assert_eq!(parse_label("HEAT_SE").query, "heat");
    }
}
