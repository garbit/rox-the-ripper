//! Tell which episode a title is from what is said in it.
//!
//! The subtitles read off a ripped title are compared with a published
//! subtitle file for an episode. The two are never word for word the same
//! (different line breaks, a misread letter here and there, sound effects in
//! one and not the other), so what is compared is runs of three words: the
//! share of the title's runs that also occur in the episode's file. The
//! right episode shares most of them; any other shares almost none.

use std::collections::HashSet;

/// A title's subtitles are the same episode as a published file when at
/// least this share of its three-word runs are in the file. Measured on
/// real discs, the right episode shares well over half and a wrong episode
/// of the same series a few in a hundred.
pub const SAME_EPISODE: f32 = 0.30;
/// Fewer runs than this is too little dialogue to judge by.
pub const MIN_RUNS: usize = 60;

/// What is said, as the set of every run of three words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Spoken {
    runs: HashSet<[String; 3]>,
}

impl Spoken {
    /// From subtitle lines in order.
    pub fn from_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> Self {
        let words: Vec<String> = lines.into_iter().flat_map(words).collect();
        Self {
            runs: words
                .windows(3)
                .map(|run| [run[0].clone(), run[1].clone(), run[2].clone()])
                .collect(),
        }
    }

    /// From a published subtitle file (SubRip, `.srt`).
    pub fn from_srt(srt: &str) -> Self {
        Self::from_lines(srt_lines(srt).iter().map(String::as_str))
    }

    pub fn len(&self) -> usize {
        self.runs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// The share of this dialogue's runs that also occur in `other`, from 0
    /// to 1.
    pub fn share_in(&self, other: &Spoken) -> f32 {
        if self.runs.is_empty() {
            return 0.0;
        }
        let shared = self.runs.iter().filter(|r| other.runs.contains(*r)).count();
        shared as f32 / self.runs.len() as f32
    }

    /// True when this is enough dialogue to judge by and `other` is the
    /// same episode.
    pub fn is_same_episode(&self, other: &Spoken) -> bool {
        self.len() >= MIN_RUNS && self.share_in(other) >= SAME_EPISODE
    }
}

/// The spoken words of one subtitle line, in lower case. Left out: who is
/// speaking (`ELLIOT:`), sounds (`(SIGHS)`, `[door slams]`), music, and
/// formatting.
fn words(line: &str) -> Vec<String> {
    let mut plain = String::with_capacity(line.len());
    let mut depth = 0u32;
    let mut in_tag = false;
    for c in line.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            '<' | '{' => in_tag = true,
            '>' | '}' => in_tag = false,
            // A lone upright bar is how a capital I is often misread.
            '|' if depth == 0 && !in_tag => plain.push('i'),
            _ if depth == 0 && !in_tag => plain.push(c),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for word in plain.split_whitespace() {
        // A speaker's name: capitals ending in a colon.
        let label =
            word.ends_with(':') && word.len() > 1 && word.chars().all(|c| !c.is_lowercase());
        if label {
            // Any capitals before it were the rest of the name ("MR. ROBOT:").
            while out.last().is_some_and(|w: &(String, bool)| w.1) {
                out.pop();
            }
            continue;
        }
        let shouted =
            word.chars().any(char::is_alphabetic) && word.chars().all(|c| !c.is_lowercase());
        let cleaned: String = word
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        if !cleaned.is_empty() {
            out.push((cleaned, shouted));
        }
    }
    out.into_iter().map(|(word, _)| word).collect()
}

/// The text lines of a SubRip file, without its numbering and timings.
fn srt_lines(srt: &str) -> Vec<String> {
    srt.lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty() && !line.contains("-->") && !line.chars().all(|c| c.is_ascii_digit())
        })
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_said_counts() {
        assert_eq!(
            words("ELLIOT: Shit. They're in the network."),
            ["shit", "theyre", "in", "the", "network"]
        );
        assert_eq!(
            words("MR. ROBOT: | think you should"),
            ["i", "think", "you", "should"]
        );
        assert_eq!(words("(MUFFLED) Evil Corp."), ["evil", "corp"]);
        assert_eq!(
            words("<i>Bonsoir,</i> {\\an8}Elliot. [laughs]"),
            ["bonsoir", "elliot"]
        );
        assert_eq!(words("- What? - NO!"), ["what", "no"]);
        assert!(words("(SIGHS)").is_empty());
    }

    const EPISODE: &str = "1\n00:00:01,000 --> 00:00:03,000\n<i>Give a man a gun\nand he can rob a bank,</i>\n\n\
        2\n00:00:03,500 --> 00:00:06,000\nbut give a man a bank,\nand he can rob the world.\n\n\
        3\n00:00:07,000 --> 00:00:09,000\n[SIGHS]\nIt's a bit of a silly expression, actually.\n";

    #[test]
    fn a_subtitle_file_is_read_without_its_numbers_and_timings() {
        assert_eq!(srt_lines(EPISODE).len(), 6);
        let spoken = Spoken::from_srt(EPISODE);
        // Every run of three words, each counted once however often said.
        assert_eq!(spoken.len(), 25);
    }

    #[test]
    fn the_same_words_broken_and_read_differently_still_match() {
        let published = Spoken::from_srt(EPISODE);
        // Off the disc: other line breaks, a speaker's name, one misread word.
        let read = Spoken::from_lines([
            "TYRELL: \"Give a mana gun and he can rob a bank,",
            "\"but give a man a bank, and he can rob the world.\"",
            "It's a bit of a silly expression, actually.",
        ]);
        let share = read.share_in(&published);
        assert!(share > 0.7, "{share}");
        let other = Spoken::from_lines([
            "What I'm about to tell you is top secret.",
            "A conspiracy bigger than all of us.",
        ]);
        assert!(other.share_in(&published) < 0.05);
        assert_eq!(Spoken::default().share_in(&published), 0.0);
        // Three lines are too little to call it, however well they match.
        assert!(!read.is_same_episode(&published));
    }
}
