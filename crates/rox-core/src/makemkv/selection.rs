//! Choose which audio and subtitle tracks MakeMKV keeps.
//!
//! MakeMKV picks tracks with a "selection rule": comma-separated actions
//! applied to every track from left to right, later ones overriding earlier
//! ones (<https://forum.makemkv.com/forum/viewtopic.php?f=10&t=4386>). With no
//! rule of ours it keeps every track on the disc.
//!
//! The rule here is built per disc from the languages the scan found, so it
//! never asks for a language the disc lacks and can never leave a file silent.

use serde::{Deserialize, Serialize};

use super::model::Stream;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioPolicy {
    /// The user's languages plus the film's original language. Everything is
    /// kept when the original language is not known.
    #[default]
    PreferredPlusOriginal,
    /// The user's languages only.
    PreferredOnly,
    /// Every audio track.
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitlePolicy {
    /// The user's languages only.
    #[default]
    PreferredOnly,
    /// The user's languages plus the film's original language.
    SameAsAudio,
    /// Every subtitle track.
    All,
    /// No subtitles.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackPolicy {
    pub audio: AudioPolicy,
    pub subtitles: SubtitlePolicy,
}

/// Two-letter language codes (as TMDB and locales use) with the three-letter
/// codes discs use: the "bibliographic" form, and the "terminology" form where
/// it differs.
const LANGUAGES: &[(&str, &[&str])] = &[
    ("ar", &["ara"]),
    ("bg", &["bul"]),
    ("bn", &["ben"]),
    ("ca", &["cat"]),
    ("cn", &["chi", "zho"]), // TMDB's code for Cantonese
    ("cs", &["cze", "ces"]),
    ("cy", &["wel", "cym"]),
    ("da", &["dan"]),
    ("de", &["ger", "deu"]),
    ("el", &["gre", "ell"]),
    ("en", &["eng"]),
    ("es", &["spa"]),
    ("et", &["est"]),
    ("eu", &["baq", "eus"]),
    ("fa", &["per", "fas"]),
    ("fi", &["fin"]),
    ("fr", &["fre", "fra"]),
    ("ga", &["gle"]),
    ("he", &["heb"]),
    ("hi", &["hin"]),
    ("hr", &["hrv"]),
    ("hu", &["hun"]),
    ("id", &["ind"]),
    ("is", &["ice", "isl"]),
    ("it", &["ita"]),
    ("ja", &["jpn"]),
    ("ko", &["kor"]),
    ("la", &["lat"]),
    ("lt", &["lit"]),
    ("lv", &["lav"]),
    ("ms", &["may", "msa"]),
    ("nb", &["nob", "nor"]),
    ("nl", &["dut", "nld"]),
    ("no", &["nor", "nob"]),
    ("pl", &["pol"]),
    ("pt", &["por"]),
    ("ro", &["rum", "ron"]),
    ("ru", &["rus"]),
    ("sk", &["slo", "slk"]),
    ("sl", &["slv"]),
    ("sr", &["srp"]),
    ("sv", &["swe"]),
    ("af", &["afr"]),
    ("gu", &["guj"]),
    ("hy", &["arm", "hye"]),
    ("ka", &["geo", "kat"]),
    ("kn", &["kan"]),
    ("mk", &["mac", "mkd"]),
    ("ml", &["mal"]),
    ("mr", &["mar"]),
    ("pa", &["pan"]),
    ("sq", &["alb", "sqi"]),
    ("sw", &["swa"]),
    ("tl", &["tgl"]),
    ("ta", &["tam"]),
    ("te", &["tel"]),
    ("th", &["tha"]),
    ("tr", &["tur"]),
    ("uk", &["ukr"]),
    ("ur", &["urd"]),
    ("vi", &["vie"]),
    ("zh", &["chi", "zho"]),
];

/// Three-letter codes for a language given as `en`, `en-GB` or `eng`.
pub(crate) fn disc_codes(language: &str) -> Vec<String> {
    let base = language
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_lowercase();
    if base.len() == 3 {
        return vec![base];
    }
    LANGUAGES
        .iter()
        .find(|(two, _)| *two == base)
        .map(|(_, three)| three.iter().map(|c| (*c).to_owned()).collect())
        .unwrap_or_default()
}

/// What is known about the content when the rule is built.
#[derive(Debug, Clone, Copy)]
pub struct SelectionContext<'a> {
    /// The user's languages, most preferred first (`en-GB`, `en`, ...).
    pub preferred: &'a [String],
    /// The film's original language when it has been identified (`fr`).
    pub original: Option<&'a str>,
}

/// Build the selection rule for the given streams (those of every title about
/// to be ripped).
pub fn selection_rule<'a>(
    policy: TrackPolicy,
    context: SelectionContext<'_>,
    streams: impl IntoIterator<Item = &'a Stream>,
) -> String {
    let streams: Vec<&Stream> = streams.into_iter().collect();
    let on_disc = |kind: &str, languages: &[String]| -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        for language in languages {
            for code in disc_codes(language) {
                let present = streams.iter().any(|s| {
                    s.kind.as_deref() == Some(kind) && s.lang_code.as_deref() == Some(code.as_str())
                });
                if present && !found.contains(&code) {
                    found.push(code);
                }
            }
        }
        found
    };

    let preferred: Vec<String> = context.preferred.to_vec();
    let with_original: Vec<String> = preferred
        .iter()
        .cloned()
        .chain(context.original.map(str::to_owned))
        .collect();

    // An original language with no known disc code (`ml`, or TMDB's `xx`
    // for "none") is as good as unknown: dropping tracks could lose it.
    let original_known = context.original.is_some_and(|o| !disc_codes(o).is_empty());
    let audio = match policy.audio {
        AudioPolicy::All => None,
        // Without knowing the original language, nothing can safely be dropped.
        AudioPolicy::PreferredPlusOriginal if !original_known => None,
        AudioPolicy::PreferredPlusOriginal => Some(on_disc("Audio", &with_original)),
        AudioPolicy::PreferredOnly => Some(on_disc("Audio", &preferred)),
    }
    // If the disc has none of the wanted languages, keep all audio: a film in
    // the wrong language beats a silent one.
    .filter(|codes| !codes.is_empty());

    let subtitles = match policy.subtitles {
        SubtitlePolicy::All => Subtitles::All,
        SubtitlePolicy::None => Subtitles::Only(Vec::new()),
        SubtitlePolicy::PreferredOnly => Subtitles::Only(on_disc("Subtitles", &preferred)),
        SubtitlePolicy::SameAsAudio => Subtitles::Only(on_disc("Subtitles", &with_original)),
    };

    let mut rule = vec!["-sel:all".to_owned(), "+sel:video".to_owned()];
    rule.push(match &audio {
        // `nolang` keeps tracks with no language tag, which may be the only audio.
        Some(codes) => format!("+sel:(audio&({}|nolang))", codes.join("|")),
        None => "+sel:audio".to_owned(),
    });
    match &subtitles {
        Subtitles::All => rule.push("+sel:subtitle".to_owned()),
        Subtitles::Only(codes) if !codes.is_empty() => {
            rule.push(format!("+sel:(subtitle&({}))", codes.join("|")));
        }
        Subtitles::Only(_) => {}
    }
    rule.push("-sel:mvcvideo".to_owned());
    // Order tracks so the user's language comes first and becomes the default.
    rule.push("=100:all".to_owned());
    let first_choice = on_disc("Audio", &preferred)
        .into_iter()
        .chain(on_disc("Subtitles", &preferred))
        .next();
    if let Some(code) = first_choice {
        rule.push(format!("-10:({code})"));
    }
    rule.join(",")
}

enum Subtitles {
    All,
    Only(Vec<String>),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(kind: &str, lang: Option<&str>) -> Stream {
        Stream {
            index: 0,
            kind: Some(kind.to_owned()),
            codec: None,
            lang_code: lang.map(str::to_owned),
            lang_name: None,
            channels: None,
            frame_rate: None,
            video_size: None,
            aspect_ratio: None,
        }
    }

    /// The Fisher King disc: 7 audio languages, 23 subtitle languages.
    fn fisher_king() -> Vec<Stream> {
        let mut streams = vec![stream("Video", None)];
        for lang in ["eng", "fre", "ger", "ita", "spa", "rus", "hun"] {
            streams.push(stream("Audio", Some(lang)));
        }
        for lang in ["eng", "fre", "ger", "ita", "spa", "dut", "ara", "swe"] {
            streams.push(stream("Subtitles", Some(lang)));
        }
        streams
    }

    fn rule(
        policy: TrackPolicy,
        preferred: &[&str],
        original: Option<&str>,
        streams: &[Stream],
    ) -> String {
        let preferred: Vec<String> = preferred.iter().map(|s| (*s).to_owned()).collect();
        selection_rule(
            policy,
            SelectionContext {
                preferred: &preferred,
                original,
            },
            streams,
        )
    }

    #[test]
    fn language_codes() {
        assert_eq!(disc_codes("en"), ["eng"]);
        assert_eq!(disc_codes("en-GB"), ["eng"]);
        assert_eq!(disc_codes("fr"), ["fre", "fra"]);
        assert_eq!(disc_codes("de_DE"), ["ger", "deu"]);
        assert_eq!(disc_codes("ENG"), ["eng"]);
        assert!(disc_codes("xx").is_empty());
        assert!(disc_codes("").is_empty());
    }

    #[test]
    fn default_policy_for_an_english_film() {
        let rule = rule(
            TrackPolicy::default(),
            &["en-GB"],
            Some("en"),
            &fisher_king(),
        );
        assert_eq!(
            rule,
            "-sel:all,+sel:video,+sel:(audio&(eng|nolang)),+sel:(subtitle&(eng)),\
             -sel:mvcvideo,=100:all,-10:(eng)"
        );
    }

    #[test]
    fn original_language_is_added_for_a_foreign_film() {
        let rule = rule(TrackPolicy::default(), &["en"], Some("fr"), &fisher_king());
        assert!(rule.contains("+sel:(audio&(eng|fre|nolang))"), "{rule}");
        // Subtitles stay in the user's language only.
        assert!(rule.contains("+sel:(subtitle&(eng))"), "{rule}");
    }

    #[test]
    fn unidentified_disc_keeps_all_audio_but_still_filters_subtitles() {
        let rule = rule(TrackPolicy::default(), &["en"], None, &fisher_king());
        assert!(rule.contains("+sel:audio,"), "{rule}");
        assert!(rule.contains("+sel:(subtitle&(eng))"), "{rule}");
    }

    #[test]
    fn never_leaves_a_file_silent() {
        // A disc with only a German and an untagged track; the user wants English.
        let streams = vec![
            stream("Video", None),
            stream("Audio", Some("ger")),
            stream("Audio", None),
            stream("Subtitles", Some("ger")),
        ];
        let policy = TrackPolicy {
            audio: AudioPolicy::PreferredOnly,
            subtitles: SubtitlePolicy::PreferredOnly,
        };
        let rule = rule(policy, &["en"], Some("en"), &streams);
        assert_eq!(
            rule,
            "-sel:all,+sel:video,+sel:audio,-sel:mvcvideo,=100:all"
        );
    }

    #[test]
    fn uses_the_code_the_disc_uses() {
        // This disc tags French as "fra", not "fre".
        let streams = vec![
            stream("Audio", Some("fra")),
            stream("Audio", Some("eng")),
            stream("Subtitles", Some("fra")),
        ];
        let policy = TrackPolicy {
            audio: AudioPolicy::PreferredPlusOriginal,
            subtitles: SubtitlePolicy::SameAsAudio,
        };
        let rule = rule(policy, &["en"], Some("fr"), &streams);
        assert!(rule.contains("+sel:(audio&(eng|fra|nolang))"), "{rule}");
        // No English subtitles on this disc, so only French is asked for.
        assert!(rule.contains("+sel:(subtitle&(fra))"), "{rule}");
    }

    #[test]
    fn keep_everything_and_keep_no_subtitles() {
        let everything = TrackPolicy {
            audio: AudioPolicy::All,
            subtitles: SubtitlePolicy::All,
        };
        assert_eq!(
            rule(everything, &["en"], Some("en"), &fisher_king()),
            "-sel:all,+sel:video,+sel:audio,+sel:subtitle,-sel:mvcvideo,=100:all,-10:(eng)"
        );

        let no_subtitles = TrackPolicy {
            audio: AudioPolicy::PreferredOnly,
            subtitles: SubtitlePolicy::None,
        };
        let rule = rule(no_subtitles, &["en"], None, &fisher_king());
        assert!(!rule.contains("subtitle"), "{rule}");
        assert!(rule.contains("+sel:(audio&(eng|nolang))"), "{rule}");
    }

    #[test]
    fn several_preferred_languages_keep_their_order() {
        let rule = rule(
            TrackPolicy::default(),
            &["de", "en"],
            Some("en"),
            &fisher_king(),
        );
        assert!(rule.contains("+sel:(audio&(ger|eng|nolang))"), "{rule}");
        assert!(rule.contains("+sel:(subtitle&(ger|eng))"), "{rule}");
        assert!(rule.ends_with("-10:(ger)"), "{rule}");
    }

    #[test]
    fn policy_round_trips_through_settings_json() {
        let policy = TrackPolicy {
            audio: AudioPolicy::PreferredOnly,
            subtitles: SubtitlePolicy::SameAsAudio,
        };
        let json = serde_json::to_string(&policy).unwrap();
        assert_eq!(
            json,
            r#"{"audio":"preferred_only","subtitles":"same_as_audio"}"#
        );
        assert_eq!(serde_json::from_str::<TrackPolicy>(&json).unwrap(), policy);
        assert_eq!(
            serde_json::from_str::<TrackPolicy>("{}").unwrap(),
            TrackPolicy::default()
        );
    }

    #[test]
    fn an_original_language_without_a_code_keeps_every_audio_track() {
        let streams = [stream("Audio", Some("eng")), stream("Audio", Some("mal"))];
        let preferred = ["en-GB".to_owned()];
        let rule = selection_rule(
            TrackPolicy::default(),
            SelectionContext {
                preferred: &preferred,
                original: Some("xx"),
            },
            streams.iter(),
        );
        assert!(!rule.contains("audio&"), "{rule}");
    }
}
