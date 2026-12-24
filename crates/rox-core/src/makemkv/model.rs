//! Typed view of what MakeMKV reports about drives and discs.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::attr;
use super::robot::RobotLine;

/// Drive state, from the second field of a `DRV` line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveState {
    /// Tray closed, no disc.
    EmptyClosed,
    /// Tray open.
    EmptyOpen,
    /// A disc is loaded and readable.
    Inserted,
    /// A disc is being loaded.
    Loading,
    /// No drive at this index.
    NoDrive,
    Unknown,
}

impl DriveState {
    pub fn from_code(code: u32) -> Self {
        match code {
            0 => Self::EmptyClosed,
            1 => Self::EmptyOpen,
            2 => Self::Inserted,
            3 => Self::Loading,
            256 => Self::NoDrive,
            _ => Self::Unknown,
        }
    }
}

/// An optical drive as listed by MakeMKV.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drive {
    /// MakeMKV's own index, used as `disc:<index>`.
    pub index: u32,
    pub state: DriveState,
    pub state_code: u32,
    pub flags: u32,
    pub drive_name: String,
    /// Volume label of the loaded disc; empty when there is none.
    pub disc_name: String,
    /// Operating-system device path, when MakeMKV reports one.
    pub device: Option<String>,
}

impl Drive {
    pub fn from_line(line: &RobotLine) -> Option<Self> {
        let RobotLine::Drive {
            index,
            state,
            flags,
            drive_name,
            disc_name,
            device,
            ..
        } = line
        else {
            return None;
        };
        Some(Self {
            index: *index,
            state: DriveState::from_code(*state),
            state_code: *state,
            flags: *flags,
            drive_name: drive_name.clone(),
            disc_name: disc_name.clone(),
            device: device.clone(),
        })
    }
}

/// A `MSG` line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub code: u32,
    pub flags: u32,
    pub text: String,
    pub params: Vec<String>,
}

impl Message {
    pub fn from_line(line: &RobotLine) -> Option<Self> {
        let RobotLine::Message {
            code,
            flags,
            text,
            params,
        } = line
        else {
            return None;
        };
        Some(Self {
            code: *code,
            flags: *flags,
            text: text.clone(),
            params: params.clone(),
        })
    }
}

/// One audio, video or subtitle stream inside a title.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stream {
    pub index: u32,
    /// "Video", "Audio" or "Subtitles" as MakeMKV names it.
    pub kind: Option<String>,
    pub codec: Option<String>,
    pub lang_code: Option<String>,
    pub lang_name: Option<String>,
    pub channels: Option<u32>,
    pub frame_rate: Option<f64>,
    pub video_size: Option<String>,
    pub aspect_ratio: Option<String>,
}

/// One title on a disc (a film, an episode, an extra).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Title {
    /// Index among titles that passed the `--minlength` filter. It is only
    /// valid for a later `mkv` call made with the same `--minlength`.
    pub id: u32,
    pub name: Option<String>,
    pub duration_secs: Option<u32>,
    pub size_bytes: Option<u64>,
    pub chapters: Option<u32>,
    pub source_file: Option<String>,
    pub original_title_id: Option<u32>,
    pub segments_count: Option<u32>,
    pub segments_map: Option<String>,
    pub output_file: Option<String>,
    pub streams: Vec<Stream>,
}

impl Title {
    /// Frame rate of the first video stream.
    pub fn frame_rate(&self) -> Option<f64> {
        self.streams.iter().find_map(|s| s.frame_rate)
    }
}

/// The result of `makemkvcon info` for one disc.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DiscScan {
    pub name: Option<String>,
    pub volume_name: Option<String>,
    pub disc_type: Option<String>,
    /// The `--minlength` the scan ran with; title ids depend on it.
    pub min_length_secs: u32,
    pub titles: Vec<Title>,
    pub messages: Vec<Message>,
    /// MakeMKV's output, line by line, as TheDiscDB accepts it when a disc
    /// is contributed. Not kept in job records.
    #[serde(skip)]
    pub log: Vec<String>,
}

impl DiscScan {
    /// A scan rebuilt from MakeMKV's output as kept in a job's folder (see
    /// [`DiscScan::log`]), so a rip can be looked at again without the disc.
    pub fn from_log(log: &str, min_length_secs: u32) -> Self {
        let mut builder = ScanBuilder::default();
        for line in log.lines() {
            builder.push(&super::robot::parse_line(line));
        }
        let mut scan = builder.finish(min_length_secs);
        scan.log = log.lines().map(str::to_owned).collect();
        scan
    }

    /// Names to try when identifying the disc, most informative first.
    ///
    /// MakeMKV's own disc name comes first: it is often the real title even
    /// when the volume label is a useless `DVD_VIDEO`.
    pub fn labels(&self) -> Vec<&str> {
        let mut labels: Vec<&str> = Vec::new();
        for label in [self.name.as_deref(), self.volume_name.as_deref()]
            .into_iter()
            .flatten()
        {
            if !label.trim().is_empty() && !labels.contains(&label) {
                labels.push(label);
            }
        }
        labels
    }
}

type Attrs = BTreeMap<u32, String>;

#[derive(Default)]
struct TitleAttrs {
    attrs: Attrs,
    streams: BTreeMap<u32, Attrs>,
}

/// Accumulates robot lines from an `info` run into a [`DiscScan`].
#[derive(Default)]
pub struct ScanBuilder {
    disc: Attrs,
    titles: BTreeMap<u32, TitleAttrs>,
    messages: Vec<Message>,
}

impl ScanBuilder {
    pub fn push(&mut self, line: &RobotLine) {
        match line {
            RobotLine::DiscInfo { attr, value, .. } => {
                self.disc.insert(*attr, value.clone());
            }
            RobotLine::TitleInfo {
                title, attr, value, ..
            } => {
                self.titles
                    .entry(*title)
                    .or_default()
                    .attrs
                    .insert(*attr, value.clone());
            }
            RobotLine::StreamInfo {
                title,
                stream,
                attr,
                value,
                ..
            } => {
                self.titles
                    .entry(*title)
                    .or_default()
                    .streams
                    .entry(*stream)
                    .or_default()
                    .insert(*attr, value.clone());
            }
            RobotLine::Message { .. } => self.messages.extend(Message::from_line(line)),
            _ => {}
        }
    }

    pub fn finish(self, min_length_secs: u32) -> DiscScan {
        let titles = self
            .titles
            .into_iter()
            .map(|(id, t)| Title {
                id,
                name: text(&t.attrs, attr::NAME),
                duration_secs: t.attrs.get(&attr::DURATION).and_then(|v| parse_duration(v)),
                size_bytes: number(&t.attrs, attr::DISK_SIZE_BYTES),
                chapters: number(&t.attrs, attr::CHAPTER_COUNT),
                source_file: text(&t.attrs, attr::SOURCE_FILE_NAME),
                original_title_id: number(&t.attrs, attr::ORIGINAL_TITLE_ID),
                segments_count: number(&t.attrs, attr::SEGMENTS_COUNT),
                segments_map: text(&t.attrs, attr::SEGMENTS_MAP),
                output_file: text(&t.attrs, attr::OUTPUT_FILE_NAME),
                streams: t
                    .streams
                    .into_iter()
                    .map(|(index, a)| Stream {
                        index,
                        kind: text(&a, attr::TYPE),
                        codec: text(&a, attr::CODEC_SHORT).or_else(|| text(&a, attr::CODEC_ID)),
                        lang_code: text(&a, attr::LANG_CODE),
                        lang_name: text(&a, attr::LANG_NAME),
                        channels: number(&a, attr::AUDIO_CHANNELS),
                        frame_rate: a
                            .get(&attr::VIDEO_FRAME_RATE)
                            .and_then(|v| parse_frame_rate(v)),
                        video_size: text(&a, attr::VIDEO_SIZE),
                        aspect_ratio: text(&a, attr::VIDEO_ASPECT_RATIO),
                    })
                    .collect(),
            })
            .collect();

        DiscScan {
            name: text(&self.disc, attr::NAME),
            volume_name: text(&self.disc, attr::VOLUME_NAME),
            disc_type: text(&self.disc, attr::TYPE),
            min_length_secs,
            titles,
            messages: self.messages,
            log: Vec::new(),
        }
    }
}

fn text(attrs: &Attrs, id: u32) -> Option<String> {
    attrs.get(&id).filter(|v| !v.is_empty()).cloned()
}

fn number<T: std::str::FromStr>(attrs: &Attrs, id: u32) -> Option<T> {
    attrs.get(&id)?.trim().parse().ok()
}

/// Parse `H:MM:SS` (or `MM:SS`) into seconds.
pub fn parse_duration(value: &str) -> Option<u32> {
    let mut total: u32 = 0;
    let mut parts = 0;
    for part in value.trim().split(':') {
        let n: u32 = part.parse().ok()?;
        total = total.checked_mul(60)?.checked_add(n)?;
        parts += 1;
    }
    (2..=3).contains(&parts).then_some(total)
}

/// Parse a frame rate such as `25` or `29.97 (30000/1001)`.
pub fn parse_frame_rate(value: &str) -> Option<f64> {
    value
        .split_whitespace()
        .next()?
        .parse()
        .ok()
        .filter(|r: &f64| *r > 0.0)
}

/// The longest run of clips a segment map may give as a range before it is
/// taken to be something other than a list of clips.
const MAX_CLIP_RANGE: u32 = 10_000;

/// The clips a Blu-ray title plays, in order, from its segment map
/// (`800,512-514`). `None` for a title that names no playlist or clip of
/// its own, as on a DVD, and for a map that is missing or cannot be read.
pub fn clips_of(title: &Title) -> Option<Vec<u32>> {
    title.source_file.as_ref()?;
    let mut clips = Vec::new();
    for part in title.segments_map.as_deref()?.split(',') {
        let part = part.trim_matches(|c: char| c.is_whitespace() || c == '(' || c == ')');
        let (first, last) = match part.split_once('-') {
            Some((first, last)) => (first.trim().parse().ok()?, last.trim().parse().ok()?),
            None => {
                let clip: u32 = part.parse().ok()?;
                (clip, clip)
            }
        };
        if last < first || last - first > MAX_CLIP_RANGE {
            return None;
        }
        clips.extend(first..=last);
    }
    (!clips.is_empty()).then_some(clips)
}

#[cfg(test)]
mod tests {
    use super::super::robot::parse_line;
    use super::*;

    #[test]
    fn parses_durations() {
        assert_eq!(parse_duration("1:33:07"), Some(5587));
        assert_eq!(parse_duration("0:02:10"), Some(130));
        assert_eq!(parse_duration("45:00"), Some(2700));
        assert_eq!(parse_duration("90"), None);
        assert_eq!(parse_duration("1:xx:07"), None);
        assert_eq!(parse_duration(""), None);
    }

    #[test]
    fn parses_frame_rates() {
        assert_eq!(parse_frame_rate("25"), Some(25.0));
        assert_eq!(parse_frame_rate("29.97 (30000/1001)"), Some(29.97));
        assert_eq!(parse_frame_rate(""), None);
        assert_eq!(parse_frame_rate("0"), None);
    }

    /// Hand-written from the documented format. Real captures live in
    /// `tests/fixtures/makemkv/` and are checked in `real_output_tests`.
    const SYNTHETIC_SCAN: &str = r#"MSG:1005,0,1,"MakeMKV v2.0.0 darwin(arm64-release) started","%1 started","MakeMKV v2.0.0 darwin(arm64-release)"
DRV:0,2,999,1,"DVD+R-DL ASUS SDRW-08U9M-U A114","EXAMPLE_DISC","/dev/rdisk5"
TCOUNT:2
CINFO:1,6206,"DVD disc"
CINFO:2,0,"Example Disc"
CINFO:32,0,"EXAMPLE_DISC"
TINFO:0,2,0,"Example Disc"
TINFO:0,8,0,"16"
TINFO:0,9,0,"1:33:07"
TINFO:0,11,0,"5123456789"
TINFO:0,16,0,"VTS_01_1.VOB"
TINFO:0,24,0,"1"
TINFO:0,25,0,"1"
TINFO:0,26,0,"1"
TINFO:0,27,0,"title_t00.mkv"
SINFO:0,0,1,6201,"Video"
SINFO:0,0,6,0,"Mpeg2"
SINFO:0,0,19,0,"720x576"
SINFO:0,0,20,0,"16:9"
SINFO:0,0,21,0,"25"
SINFO:0,1,1,6202,"Audio"
SINFO:0,1,3,0,"eng"
SINFO:0,1,4,0,"English"
SINFO:0,1,6,0,"DD"
SINFO:0,1,14,0,"6"
TINFO:1,9,0,"0:12:30"
TINFO:1,11,0,"612345678"
TINFO:1,27,0,"title_t01.mkv"
"#;

    #[test]
    fn builds_scan_from_lines() {
        let mut builder = ScanBuilder::default();
        for line in SYNTHETIC_SCAN.lines() {
            builder.push(&parse_line(line));
        }
        let scan = builder.finish(120);

        assert_eq!(scan.name.as_deref(), Some("Example Disc"));
        assert_eq!(scan.labels(), vec!["Example Disc", "EXAMPLE_DISC"]);
        assert_eq!(scan.disc_type.as_deref(), Some("DVD disc"));
        assert_eq!(scan.min_length_secs, 120);
        assert_eq!(scan.messages.len(), 1);
        assert_eq!(scan.titles.len(), 2);

        let main = &scan.titles[0];
        assert_eq!(main.id, 0);
        assert_eq!(main.duration_secs, Some(5587));
        assert_eq!(main.size_bytes, Some(5_123_456_789));
        assert_eq!(main.chapters, Some(16));
        assert_eq!(main.original_title_id, Some(1));
        assert_eq!(main.segments_map.as_deref(), Some("1"));
        assert_eq!(main.output_file.as_deref(), Some("title_t00.mkv"));
        assert_eq!(main.frame_rate(), Some(25.0));
        assert_eq!(main.streams.len(), 2);
        assert_eq!(main.streams[1].lang_code.as_deref(), Some("eng"));
        assert_eq!(main.streams[1].channels, Some(6));

        let extra = &scan.titles[1];
        assert_eq!(extra.id, 1);
        assert_eq!(extra.duration_secs, Some(750));
        assert!(extra.streams.is_empty());
        assert_eq!(extra.frame_rate(), None);
    }

    #[test]
    fn labels_skip_missing_and_repeated_names() {
        let mut builder = ScanBuilder::default();
        builder.push(&parse_line(r#"CINFO:2,0,"SAME""#));
        builder.push(&parse_line(r#"CINFO:32,0,"SAME""#));
        assert_eq!(builder.finish(120).labels(), vec!["SAME"]);

        let mut builder = ScanBuilder::default();
        builder.push(&parse_line(r#"CINFO:32,0,"ONLY_VOLUME""#));
        assert_eq!(builder.finish(120).labels(), vec!["ONLY_VOLUME"]);

        assert!(ScanBuilder::default().finish(120).labels().is_empty());
    }
}
