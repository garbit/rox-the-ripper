//! Read the subtitles of a ripped DVD title as pictures.
//!
//! A DVD's subtitles are not text: each line is a small four-colour image
//! (VobSub). MakeMKV copies them into the file as they are. This pulls one
//! subtitle track out of a Matroska file and rebuilds each image, ready for
//! text recognition. Blu-ray subtitles (PGS) are a different format and are
//! not read yet.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use matroska_demuxer::{Frame, MatroskaFile};

const VOBSUB: &str = "S_VOBSUB";
/// Nothing on a DVD is larger than a PAL frame; a bigger size is damage.
const MAX_SIDE: usize = 1024;

/// One subtitle as it appears on screen, trimmed to its text.
#[derive(Debug, Clone, PartialEq)]
pub struct SubtitlePicture {
    /// When it appears, in seconds from the start of the title.
    pub at_secs: f64,
    pub width: usize,
    pub height: usize,
    /// One byte a pixel, row by row: dark text (towards 0) on white (255).
    pub pixels: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum SubtitleError {
    #[error("could not open the file: {0}")]
    Io(#[from] std::io::Error),
    #[error("could not read the file: {0}")]
    Unreadable(String),
    /// The file has no subtitles of a kind that can be read.
    #[error("this file has no DVD subtitles to read")]
    NoSubtitles,
}

/// The subtitles shown in the first `until_secs` of the title at `path`,
/// from the fullest DVD subtitle track in `language` (an ISO 639-2 code such
/// as `eng`), or in any language if there is none in that one.
pub fn read_subtitles(
    path: &Path,
    language: Option<&str>,
    until_secs: f64,
) -> Result<Vec<SubtitlePicture>, SubtitleError> {
    let unreadable = |e: matroska_demuxer::DemuxError| SubtitleError::Unreadable(e.to_string());
    let mut file = MatroskaFile::open(BufReader::new(File::open(path)?)).map_err(unreadable)?;
    let scale = file.info().timestamp_scale().get() as f64 / 1e9;

    // DVD subtitle tracks stored plainly, the ones in the wanted language
    // if there are any.
    let mut tracks: Vec<Track> = file
        .tracks()
        .iter()
        .filter(|t| t.codec_id() == VOBSUB && t.content_encodings().is_none())
        .map(|t| Track {
            number: t.track_number().get(),
            wanted: language.is_some_and(|l| t.language() == Some(l)),
            palette: t.codec_private().map(palette).unwrap_or(GREYS),
            packets: Vec::new(),
        })
        .collect();
    if tracks.iter().any(|t| t.wanted) {
        tracks.retain(|t| t.wanted);
    }
    if tracks.is_empty() {
        return Err(SubtitleError::NoSubtitles);
    }

    let mut frame = Frame::default();
    while file.next_frame(&mut frame).map_err(unreadable)? {
        let at_secs = frame.timestamp as f64 * scale;
        if at_secs > until_secs {
            break;
        }
        if let Some(track) = tracks.iter_mut().find(|t| t.number == frame.track) {
            track.packets.push((at_secs, frame.data.clone()));
        }
    }

    // A second track in the same language is often the few lines that are
    // shown even with subtitles off: the fullest one is the dialogue.
    let track = tracks
        .into_iter()
        .max_by_key(|t| t.packets.len())
        .ok_or(SubtitleError::NoSubtitles)?;
    let pictures: Vec<SubtitlePicture> = track
        .packets
        .iter()
        .filter_map(|(at_secs, packet)| decode(packet, &track.palette, *at_secs))
        .collect();
    if pictures.is_empty() {
        return Err(SubtitleError::NoSubtitles);
    }
    Ok(pictures)
}

struct Track {
    number: u64,
    wanted: bool,
    /// Brightness of each of the disc's sixteen colours.
    palette: [u8; 16],
    packets: Vec<(f64, Vec<u8>)>,
}

/// Used when the track carries no palette: brightness by position.
const GREYS: [u8; 16] = [
    0, 17, 34, 51, 68, 85, 102, 119, 136, 153, 170, 187, 204, 221, 238, 255,
];

/// The brightness of the sixteen colours listed in a VobSub track's header
/// (`palette: 000000, 828282, ...`).
fn palette(private: &[u8]) -> [u8; 16] {
    let text = String::from_utf8_lossy(private);
    let Some(line) = text.lines().find_map(|l| l.trim().strip_prefix("palette:")) else {
        return GREYS;
    };
    let mut found = GREYS;
    for (slot, colour) in found.iter_mut().zip(line.split(',')) {
        if let Ok(rgb) = u32::from_str_radix(colour.trim(), 16) {
            let (r, g, b) = ((rgb >> 16) & 255, (rgb >> 8) & 255, rgb & 255);
            *slot = ((r * 299 + g * 587 + b * 114) / 1000) as u8;
        }
    }
    found
}

/// What a subtitle packet's control section says about its image.
#[derive(Default)]
struct Control {
    /// The disc colour of each of the image's four colours.
    colours: [u8; 4],
    /// How solid each of the four colours is, 0 to 15; the most it ever is.
    alpha: [u8; 4],
    area: Option<(usize, usize, usize, usize)>,
    /// Where the even and the odd lines' data start.
    fields: Option<(usize, usize)>,
}

/// Rebuild one subtitle packet as a picture, or `None` if it is damaged or
/// shows nothing.
fn decode(packet: &[u8], palette: &[u8; 16], at_secs: f64) -> Option<SubtitlePicture> {
    let control = read_control(packet)?;
    let (x1, x2, y1, y2) = control.area?;
    let (even, odd) = control.fields?;
    if x2 < x1 || y2 < y1 {
        return None;
    }
    let (width, height) = (x2 - x1 + 1, y2 - y1 + 1);
    if width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }

    // Each of the four colours as a grey for reading: see-through pixels
    // are white paper, and the rest are the opposite of their brightness, so
    // the usual white letters with a black edge come out as black letters.
    let mut ink = [255u8; 4];
    for (index, grey) in ink.iter_mut().enumerate() {
        if control.alpha[index] > 0 {
            *grey = 255 - palette[usize::from(control.colours[index] & 15)];
        }
    }

    let mut pixels = vec![255u8; width * height];
    for (start, first_line) in [(even, 0), (odd, 1)] {
        let mut nibbles = Nibbles::new(packet, start);
        let mut y = first_line;
        while y < height {
            let row = &mut pixels[y * width..(y + 1) * width];
            let mut x = 0;
            while x < width {
                let (run, colour) = nibbles.run()?;
                // A run of no length fills the rest of the line.
                let run = if run == 0 {
                    width - x
                } else {
                    run.min(width - x)
                };
                row[x..x + run].fill(ink[colour]);
                x += run;
            }
            nibbles.next_byte();
            y += 2;
        }
    }
    trim(&pixels, width, height).map(|(width, height, pixels)| SubtitlePicture {
        at_secs,
        width,
        height,
        pixels,
    })
}

/// Walk the packet's control sequences. The first that sets something wins,
/// except that a colour counts as solid if any sequence makes it so (a line
/// that fades in starts see-through).
fn read_control(packet: &[u8]) -> Option<Control> {
    let word = |at: usize| -> Option<usize> {
        Some(usize::from(*packet.get(at)?) << 8 | usize::from(*packet.get(at + 1)?))
    };
    let mut control = Control::default();
    let mut colours_set = false;
    let mut sequence = word(2)?;
    // Each sequence names the next; the last names itself.
    for _ in 0..64 {
        let next = word(sequence + 2)?;
        let mut at = sequence + 4;
        loop {
            match *packet.get(at)? {
                // Show now, show, hide.
                0x00..=0x02 => at += 1,
                0x03 => {
                    let (a, b) = (*packet.get(at + 1)?, *packet.get(at + 2)?);
                    if !colours_set {
                        control.colours = [b & 15, b >> 4, a & 15, a >> 4];
                        colours_set = true;
                    }
                    at += 3;
                }
                0x04 => {
                    let (a, b) = (*packet.get(at + 1)?, *packet.get(at + 2)?);
                    for (most, now) in
                        control
                            .alpha
                            .iter_mut()
                            .zip([b & 15, b >> 4, a & 15, a >> 4])
                    {
                        *most = (*most).max(now);
                    }
                    at += 3;
                }
                0x05 => {
                    let b = packet.get(at + 1..at + 7)?;
                    let pair = |hi: u8, mid: u8, lo: u8| {
                        (
                            usize::from(hi) << 4 | usize::from(mid >> 4),
                            usize::from(mid & 15) << 8 | usize::from(lo),
                        )
                    };
                    let (x1, x2) = pair(b[0], b[1], b[2]);
                    let (y1, y2) = pair(b[3], b[4], b[5]);
                    control.area.get_or_insert((x1, x2, y1, y2));
                    at += 7;
                }
                0x06 => {
                    let fields = (word(at + 1)?, word(at + 3)?);
                    control.fields.get_or_insert(fields);
                    at += 5;
                }
                // A change of colours part-way down: skipped by its length.
                0x07 => at += 1 + word(at + 1)?.max(2),
                _ => break,
            }
        }
        if next == sequence {
            break;
        }
        sequence = next;
    }
    Some(control)
}

/// Reads a packet half a byte at a time.
struct Nibbles<'a> {
    data: &'a [u8],
    /// Position in half bytes.
    at: usize,
}

impl<'a> Nibbles<'a> {
    fn new(data: &'a [u8], byte: usize) -> Self {
        Self { data, at: byte * 2 }
    }

    fn nibble(&mut self) -> Option<usize> {
        let byte = *self.data.get(self.at / 2)?;
        let nibble = if self.at.is_multiple_of(2) {
            byte >> 4
        } else {
            byte & 15
        };
        self.at += 1;
        Some(usize::from(nibble))
    }

    /// The next run of pixels: how many, and which of the four colours. The
    /// longer the run, the more half bytes it takes to write.
    fn run(&mut self) -> Option<(usize, usize)> {
        let mut code = self.nibble()?;
        if code < 0x4 {
            code = code << 4 | self.nibble()?;
            if code < 0x10 {
                code = code << 4 | self.nibble()?;
                if code < 0x40 {
                    code = code << 4 | self.nibble()?;
                }
            }
        }
        Some((code >> 2, code & 3))
    }

    /// Each line starts on a whole byte.
    fn next_byte(&mut self) {
        self.at += self.at % 2;
    }
}

/// Cut a picture down to the box around its ink, with a small margin.
fn trim(pixels: &[u8], width: usize, height: usize) -> Option<(usize, usize, Vec<u8>)> {
    const MARGIN: usize = 4;
    let inked = |x: usize, y: usize| pixels[y * width + x] < 128;
    let rows: Vec<usize> = (0..height)
        .filter(|&y| (0..width).any(|x| inked(x, y)))
        .collect();
    let columns: Vec<usize> = (0..width)
        .filter(|&x| (0..height).any(|y| inked(x, y)))
        .collect();
    let (top, bottom) = (*rows.first()?, *rows.last()?);
    let (left, right) = (*columns.first()?, *columns.last()?);
    let (out_w, out_h) = (right - left + 1 + 2 * MARGIN, bottom - top + 1 + 2 * MARGIN);
    let mut out = vec![255u8; out_w * out_h];
    for y in top..=bottom {
        let from = &pixels[y * width + left..=y * width + right];
        let to = (y - top + MARGIN) * out_w + MARGIN;
        out[to..to + from.len()].copy_from_slice(from);
    }
    Some((out_w, out_h, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A packet showing a 6×4 picture: a see-through border round a 4×2
    /// block of colour 1, written as runs.
    fn packet() -> Vec<u8> {
        // Even lines (0 and 2) then odd lines (1 and 3); each run is one
        // half byte (length in the top two bits, colour in the bottom two).
        // Line 0 and 3: six of colour 0, as "fill the line" (four zeros).
        // Lines 1 and 2: one of colour 0, four of colour 1 (two runs of two
        // would also do), one of colour 0.
        let blank = [0x00, 0x00];
        let block = [0x49, 0x94, 0x00]; // 1×c0, 2×c1, 2×c1, 1×c0, then padding
        let mut data = vec![0u8; 4];
        let even = data.len();
        data.extend(blank);
        data.extend(block);
        let odd = data.len();
        data.extend(block);
        data.extend(blank);
        let control = data.len();
        data.extend([0x00, 0x00]); // when
        data.extend([(control >> 8) as u8, control as u8]); // next: itself
        data.extend([0x03, 0x32, 0x10]); // colours 3,2,1,0 of the disc
        data.extend([0x04, 0xff, 0xf0]); // colour 0 see-through
        data.extend([0x05, 0x00, 0x00, 0x05, 0x00, 0x00, 0x03]); // x 0..5, y 0..3
        data.extend([0x06, 0, even as u8, 0, odd as u8]);
        data.extend([0x01, 0xff]);
        let size = data.len();
        data[0..2].copy_from_slice(&[(size >> 8) as u8, size as u8]);
        data[2..4].copy_from_slice(&[(control >> 8) as u8, control as u8]);
        data
    }

    #[test]
    fn a_packet_becomes_dark_text_on_white_trimmed_to_the_ink() {
        // Disc colour 1 is white: it comes out as black ink.
        let mut palette = [0u8; 16];
        palette[1] = 255;
        let picture = decode(&packet(), &palette, 12.5).unwrap();
        assert_eq!(picture.at_secs, 12.5);
        // The 4×2 block with a margin of 4 all round.
        assert_eq!((picture.width, picture.height), (12, 10));
        let ink: usize = picture.pixels.iter().filter(|p| **p == 0).count();
        assert_eq!(ink, 8);
        assert_eq!(picture.pixels[4 * 12 + 4], 0);
        assert_eq!(picture.pixels[0], 255);
    }

    #[test]
    fn damaged_packets_are_skipped_not_fatal() {
        let palette = [255u8; 16];
        assert!(decode(&[], &palette, 0.0).is_none());
        assert!(decode(&[0, 4, 0, 9], &palette, 0.0).is_none());
        let mut cut = packet();
        cut.truncate(8);
        assert!(decode(&cut, &palette, 0.0).is_none());
        // Ink no darker than the paper shows nothing.
        assert!(decode(&packet(), &[0u8; 16], 0.0).is_none());
    }

    #[test]
    fn the_palette_is_read_from_the_track_header() {
        let header = b"# VobSub index file, v7\nsize: 720x576\npalette: 000000, ffffff, 808080\n";
        let found = palette(header);
        assert_eq!(&found[..3], [0, 255, 128]);
        assert_eq!(found[3], GREYS[3]);
        assert_eq!(palette(b"no palette here"), GREYS);
    }

    #[test]
    fn a_missing_file_is_an_error() {
        let missing = read_subtitles(Path::new("/nonexistent/x.mkv"), Some("eng"), 60.0);
        assert!(matches!(missing, Err(SubtitleError::Io(_))));
    }
}
