//! Checks against output captured from MakeMKV 2.0.0 on macOS with an ASUS
//! SDRW-08U9M-U drive and a PAL DVD whose volume label is the generic
//! `DVD_VIDEO`. Only the drive's serial number and the output path were edited.

use super::model::{Drive, DriveState, ScanBuilder};
use super::robot::{RobotLine, parse_line};
use super::runner::MessageLog;
use crate::classify::{DiscKind, DropReason, classify};
use crate::identify::best_label;
use crate::source::title_facts;

const DRIVES: &str = include_str!("../../tests/fixtures/makemkv/drives-disc-inserted.txt");
const DRIVES_TRAY_OPEN: &str = include_str!("../../tests/fixtures/makemkv/drives-tray-open.txt");
const SCAN: &str = include_str!("../../tests/fixtures/makemkv/scan-dvd-video.txt");
const RIP: &str = include_str!("../../tests/fixtures/makemkv/rip-one-title.txt");

fn lines(text: &str) -> Vec<RobotLine> {
    text.lines().map(parse_line).collect()
}

#[test]
fn every_real_line_is_understood() {
    for (name, text) in [
        ("drives", DRIVES),
        ("tray open", DRIVES_TRAY_OPEN),
        ("scan", SCAN),
        ("rip", RIP),
    ] {
        let unknown: Vec<_> = lines(text)
            .into_iter()
            .filter(|l| matches!(l, RobotLine::Unrecognized(_)))
            .collect();
        assert!(unknown.is_empty(), "{name}: {unknown:?}");
    }
}

#[test]
fn drive_listing() {
    let all: Vec<Drive> = lines(DRIVES).iter().filter_map(Drive::from_line).collect();
    assert_eq!(all.len(), 16, "MakeMKV always lists 16 slots");
    let present: Vec<&Drive> = all
        .iter()
        .filter(|d| d.state != DriveState::NoDrive)
        .collect();
    assert_eq!(present.len(), 1);
    let drive = present[0];
    assert_eq!(drive.index, 0);
    assert_eq!(drive.state, DriveState::Inserted);
    assert_eq!(drive.disc_name, "DVD_VIDEO");
    assert_eq!(drive.device.as_deref(), Some("/dev/rdisk5"));
    assert!(drive.drive_name.contains("ASUS SDRW-08U9M-U"));
}

#[test]
fn drive_listing_with_the_tray_open() {
    let present: Vec<Drive> = lines(DRIVES_TRAY_OPEN)
        .iter()
        .filter_map(Drive::from_line)
        .filter(|d| d.state != DriveState::NoDrive)
        .collect();
    assert_eq!(present.len(), 1);
    assert_eq!(present[0].state, DriveState::EmptyOpen);
    assert_eq!(present[0].disc_name, "");
    assert_eq!(present[0].device, None, "no device node without a disc");
}

#[test]
fn disc_scan() {
    let mut builder = ScanBuilder::default();
    for line in lines(SCAN) {
        builder.push(&line);
    }
    let scan = builder.finish(120);

    assert_eq!(scan.name.as_deref(), Some("The Fisher King"));
    assert_eq!(scan.volume_name.as_deref(), Some("DVD_VIDEO"));
    assert_eq!(scan.disc_type.as_deref(), Some("DVD disc"));
    assert_eq!(scan.labels(), vec!["The Fisher King", "DVD_VIDEO"]);

    let durations: Vec<_> = scan.titles.iter().map(|t| t.duration_secs).collect();
    assert_eq!(
        durations,
        [Some(7909), Some(136), Some(164), Some(149), Some(129)]
    );

    let feature = &scan.titles[0];
    assert_eq!(feature.id, 0);
    assert_eq!(feature.size_bytes, Some(7_051_618_304));
    assert_eq!(feature.chapters, Some(28));
    assert_eq!(feature.original_title_id, Some(1));
    assert_eq!(feature.segments_count, Some(1));
    assert_eq!(feature.segments_map.as_deref(), Some("1-30"));
    assert_eq!(
        feature.output_file.as_deref(),
        Some("The Fisher King-A5_t00.mkv")
    );
    assert_eq!(feature.frame_rate(), Some(25.0), "a PAL disc");

    let count = |kind: &str| {
        feature
            .streams
            .iter()
            .filter(|s| s.kind.as_deref() == Some(kind))
            .count()
    };
    assert_eq!(
        (count("Video"), count("Audio"), count("Subtitles")),
        (1, 7, 23)
    );
    let audio: Vec<_> = feature
        .streams
        .iter()
        .filter(|s| s.kind.as_deref() == Some("Audio"))
        .filter_map(|s| s.lang_code.as_deref())
        .collect();
    assert_eq!(audio, ["eng", "fre", "ger", "ita", "spa", "rus", "hun"]);

    // Original title ids skip 2: MakeMKV dropped a title under the minimum length.
    let originals: Vec<_> = scan.titles.iter().map(|t| t.original_title_id).collect();
    assert_eq!(originals, [Some(1), Some(3), Some(4), Some(5), Some(6)]);
}

#[test]
fn scanned_disc_is_classified_and_labelled() {
    let mut builder = ScanBuilder::default();
    for line in lines(SCAN) {
        builder.push(&line);
    }
    let scan = builder.finish(120);

    let classification = classify(&title_facts(&scan));
    assert_eq!(
        classification.kind,
        DiscKind::Movie {
            main: 0,
            alternates: vec![]
        }
    );
    assert_eq!(
        classification.dropped,
        vec![
            (1, DropReason::Extra),
            (2, DropReason::Extra),
            (3, DropReason::Extra),
            (4, DropReason::Extra)
        ]
    );

    // The volume label is useless; MakeMKV's disc name is not.
    let label = best_label(scan.labels());
    assert_eq!(label.query, "the fisher king");
    assert!(!label.generic);
}

#[test]
fn rip_of_one_title() {
    let parsed = lines(RIP);
    let mut log = MessageLog::default();
    for line in &parsed {
        log.push(line);
    }
    assert_eq!(log.rip_result().unwrap(), (1, 0));

    let progress: Vec<(u32, u32, u32)> = parsed
        .iter()
        .filter_map(|l| match l {
            RobotLine::Progress {
                current,
                total,
                max,
            } => Some((*current, *total, *max)),
            _ => None,
        })
        .collect();
    assert!(progress.len() > 100);
    assert!(progress.iter().all(|(_, _, max)| *max == 65536));
    assert_eq!(progress.last(), Some(&(65536, 65536, 65536)));

    let tasks: Vec<&str> = parsed
        .iter()
        .filter_map(|l| match l {
            RobotLine::CurrentTask { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert!(tasks.contains(&"Saving to MKV file"));
}
