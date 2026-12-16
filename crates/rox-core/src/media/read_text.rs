//! Turn subtitle pictures into text.
//!
//! The pictures are laid out down a page, a few dozen at a time, and each
//! page is read in one go: by the operating system's own text recognition
//! on a Mac, and otherwise by `tesseract` if it is installed. Every line
//! read is matched back to the subtitle it came from by where it sits on
//! the page.

use std::path::PathBuf;
use std::process::Command;

use super::subtitles::{SubtitleError, SubtitlePicture, read_subtitles};
use crate::makemkv::selection::disc_codes;

/// Subtitles to a page.
const PER_PAGE: usize = 24;
/// White space between subtitles and round the page, in pixels.
const GAP: usize = 28;

/// One subtitle as text.
#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleLine {
    pub at_secs: f64,
    pub text: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ReadTextError {
    #[error(
        "this computer has nothing to read subtitle pictures with; install Tesseract to use this"
    )]
    NoReader,
    #[error("text recognition failed: {0}")]
    Failed(String),
}

/// What reads a page. `language` is a tag such as `en-GB`.
pub trait PageReader {
    /// The lines on the page, each with how far down the page its middle
    /// is, in pixels.
    fn read(&self, page: &Page, language: &str) -> Result<Vec<(f32, String)>, ReadTextError>;
}

/// A white page of dark text, one byte a pixel.
pub struct Page {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

impl Page {
    fn png(&self) -> Result<Vec<u8>, ReadTextError> {
        let failed = |e: png::EncodingError| ReadTextError::Failed(e.to_string());
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, self.width as u32, self.height as u32);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(failed)?;
        writer.write_image_data(&self.pixels).map_err(failed)?;
        writer.finish().map_err(failed)?;
        Ok(out)
    }
}

/// The start of a title is skipped: a "previously on" there repeats what
/// was said in other episodes.
const SPOKEN_FROM_SECS: f64 = 120.0;
/// A quarter of an hour of talk tells one episode from another.
const SPOKEN_UNTIL_SECS: f64 = 900.0;

#[derive(Debug, thiserror::Error)]
pub enum SpokenError {
    #[error(transparent)]
    Subtitles(#[from] SubtitleError),
    #[error(transparent)]
    Text(#[from] ReadTextError),
    #[error("reading the subtitles was cut short")]
    CutShort,
}

/// What is said near the start of the video file at `path`, read off its
/// subtitle pictures, a line a subtitle. `language` is a tag such as
/// `en-GB`. Takes a few seconds, on a thread of its own.
pub async fn spoken_lines(path: PathBuf, language: String) -> Result<Vec<String>, SpokenError> {
    tokio::task::spawn_blocking(move || {
        let reader = system_reader().ok_or(ReadTextError::NoReader)?;
        let on_disc = disc_codes(&language);
        let pictures = read_subtitles(
            &path,
            on_disc.first().map(String::as_str),
            SPOKEN_UNTIL_SECS,
        )?;
        let pictures: Vec<SubtitlePicture> = pictures
            .into_iter()
            .filter(|picture| picture.at_secs >= SPOKEN_FROM_SECS)
            .collect();
        let lines = read_text(reader.as_ref(), &pictures, &language)?;
        Ok(lines.into_iter().map(|line| line.text).collect())
    })
    .await
    .unwrap_or(Err(SpokenError::CutShort))
}

/// The best reader this computer has, if any.
pub fn system_reader() -> Option<Box<dyn PageReader + Send + Sync>> {
    #[cfg(target_os = "macos")]
    {
        Some(Box::new(vision::Vision))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Tesseract::find().map(|t| Box::new(t) as Box<dyn PageReader + Send + Sync>)
    }
}

/// Read every picture's text. Pictures nothing could be read from are left
/// out.
pub fn read_text(
    reader: &dyn PageReader,
    pictures: &[SubtitlePicture],
    language: &str,
) -> Result<Vec<SubtitleLine>, ReadTextError> {
    let mut lines = Vec::new();
    for batch in pictures.chunks(PER_PAGE) {
        let (page, bands) = lay_out(batch);
        let mut texts: Vec<Vec<(f32, String)>> = vec![Vec::new(); batch.len()];
        for (middle, text) in reader.read(&page, language)? {
            // The subtitle whose band on the page the line's middle is in.
            let owner = bands
                .iter()
                .position(|(top, bottom)| middle >= *top && middle < *bottom);
            if let Some(owner) = owner {
                texts[owner].push((middle, text));
            }
        }
        for (picture, mut parts) in batch.iter().zip(texts) {
            parts.sort_by(|a, b| a.0.total_cmp(&b.0));
            let text = parts
                .iter()
                .map(|(_, text)| text.trim())
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if !text.is_empty() {
                lines.push(SubtitleLine {
                    at_secs: picture.at_secs,
                    text,
                });
            }
        }
    }
    Ok(lines)
}

/// Stack pictures down a page. Returns the page and, for each picture, the
/// band of the page that is its own (half the gap either side of it).
fn lay_out(pictures: &[SubtitlePicture]) -> (Page, Vec<(f32, f32)>) {
    let width = pictures.iter().map(|p| p.width).max().unwrap_or(0) + 2 * GAP;
    let height = pictures.iter().map(|p| p.height + GAP).sum::<usize>() + GAP;
    let mut pixels = vec![255u8; width * height];
    let mut bands = Vec::with_capacity(pictures.len());
    let mut top = GAP;
    for picture in pictures {
        for y in 0..picture.height {
            let from = &picture.pixels[y * picture.width..(y + 1) * picture.width];
            let to = (top + y) * width + GAP;
            pixels[to..to + picture.width].copy_from_slice(from);
        }
        bands.push((
            (top - GAP / 2) as f32,
            (top + picture.height + GAP / 2) as f32,
        ));
        top += picture.height + GAP;
    }
    (
        Page {
            width,
            height,
            pixels,
        },
        bands,
    )
}

/// The `tesseract` command-line tool.
pub struct Tesseract {
    tool: PathBuf,
}

impl Tesseract {
    /// Where `tesseract` is, if it is installed. An app started from the
    /// Dock or a menu does not get the shell's search path, so the usual
    /// places are tried as well.
    pub fn find() -> Option<Self> {
        let mut places: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect())
            .unwrap_or_default();
        places.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
        let names: &[&str] = if cfg!(windows) {
            &["tesseract.exe"]
        } else {
            &["tesseract"]
        };
        if cfg!(windows) {
            places.push(PathBuf::from(r"C:\Program Files\Tesseract-OCR"));
        }
        places
            .iter()
            .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
            .find(|tool| tool.is_file())
            .map(|tool| Self { tool })
    }
}

impl PageReader for Tesseract {
    fn read(&self, page: &Page, language: &str) -> Result<Vec<(f32, String)>, ReadTextError> {
        let failed = |e: std::io::Error| ReadTextError::Failed(e.to_string());
        // Tesseract names languages by three letters; only English ships
        // with it by default, so that is what is asked for.
        let _ = language;
        let file = std::env::temp_dir().join(format!(
            "rox-subtitles-{}-{:p}.png",
            std::process::id(),
            page.pixels.as_ptr()
        ));
        std::fs::write(&file, page.png()?).map_err(failed)?;
        let output = Command::new(&self.tool)
            .arg(&file)
            .args(["-", "--psm", "6", "-l", "eng", "tsv"])
            .output();
        let _ = std::fs::remove_file(&file);
        let output = output.map_err(failed)?;
        if !output.status.success() {
            return Err(ReadTextError::Failed(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        Ok(tsv_lines(&String::from_utf8_lossy(&output.stdout)))
    }
}

/// Tesseract's table of words, gathered into lines: each with the middle of
/// its first word, down the page.
fn tsv_lines(tsv: &str) -> Vec<(f32, String)> {
    let mut lines: Vec<((u32, u32, u32), f32, String)> = Vec::new();
    for row in tsv.lines().skip(1) {
        let cells: Vec<&str> = row.split('\t').collect();
        // level, page, block, paragraph, line, word, left, top, width,
        // height, confidence, text
        if cells.len() < 12 || cells[0] != "5" || cells[11].trim().is_empty() {
            continue;
        }
        let number = |i: usize| cells[i].parse::<u32>().unwrap_or(0);
        let key = (number(2), number(3), number(4));
        let middle = number(7) as f32 + number(9) as f32 / 2.0;
        match lines.last_mut() {
            Some((last, _, text)) if *last == key => {
                text.push(' ');
                text.push_str(cells[11].trim());
            }
            _ => lines.push((key, middle, cells[11].trim().to_owned())),
        }
    }
    lines
        .into_iter()
        .map(|(_, middle, text)| (middle, text))
        .collect()
}

#[cfg(target_os = "macos")]
mod vision {
    //! macOS's own text recognition (the Vision framework).

    use objc2::AnyThread;
    use objc2::rc::Retained;
    use objc2_foundation::{NSArray, NSData, NSDictionary, NSString};
    use objc2_vision::{
        VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel,
    };

    use super::{Page, PageReader, ReadTextError};

    pub struct Vision;

    impl PageReader for Vision {
        fn read(&self, page: &Page, language: &str) -> Result<Vec<(f32, String)>, ReadTextError> {
            let png = page.png()?;
            let data = NSData::with_bytes(&png);
            let handler = VNImageRequestHandler::initWithData_options(
                VNImageRequestHandler::alloc(),
                &data,
                &NSDictionary::new(),
            );
            let request = VNRecognizeTextRequest::new();
            request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
            request.setUsesLanguageCorrection(true);
            request.setRecognitionLanguages(&NSArray::from_retained_slice(&[NSString::from_str(
                language,
            )]));
            let as_request: Retained<VNRequest> =
                Retained::into_super(Retained::into_super(request.clone()));
            handler
                .performRequests_error(&NSArray::from_retained_slice(&[as_request]))
                .map_err(|e| ReadTextError::Failed(e.localizedDescription().to_string()))?;

            let mut lines = Vec::new();
            for observation in request.results().iter().flatten() {
                let Some(best) = observation.topCandidates(1).iter().next() else {
                    continue;
                };
                // Vision measures from the bottom of the page, as a fraction.
                // The one unsafe call in the app: the binding marks this
                // getter unsafe, though it only copies four numbers out of
                // an object held here.
                #[allow(unsafe_code)]
                let bounds = unsafe { observation.boundingBox() };
                let middle = 1.0 - (bounds.origin.y + bounds.size.height / 2.0);
                lines.push((
                    middle as f32 * page.height as f32,
                    best.string().to_string(),
                ));
            }
            Ok(lines)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(at_secs: f64, width: usize, height: usize) -> SubtitlePicture {
        SubtitlePicture {
            at_secs,
            width,
            height,
            pixels: vec![0; width * height],
        }
    }

    /// Reads whatever it is told is on the page.
    struct Canned(Vec<(f32, &'static str)>);

    impl PageReader for Canned {
        fn read(&self, _: &Page, _: &str) -> Result<Vec<(f32, String)>, ReadTextError> {
            Ok(self.0.iter().map(|(y, t)| (*y, (*t).to_owned())).collect())
        }
    }

    #[test]
    fn lines_go_back_to_the_subtitle_they_sit_in() {
        // Two subtitles 40 pixels tall: the first from 28 to 68 down the
        // page, the second from 96 to 136.
        let pictures = [picture(1.0, 100, 40), picture(2.5, 80, 40)];
        let (page, bands) = lay_out(&pictures);
        assert_eq!((page.width, page.height), (156, 164));
        assert_eq!(bands, [(14.0, 82.0), (82.0, 150.0)]);
        assert_eq!(page.pixels[28 * 156 + 28], 0);
        assert_eq!(page.pixels[0], 255);

        // Out of order, a two-line subtitle, and a stray mark off the end.
        let reader = Canned(vec![
            (120.0, "second"),
            (60.0, "line two"),
            (40.0, "line one"),
            (160.0, "stray"),
        ]);
        let lines = read_text(&reader, &pictures, "en-GB").unwrap();
        assert_eq!(
            lines,
            [
                SubtitleLine {
                    at_secs: 1.0,
                    text: "line one line two".into()
                },
                SubtitleLine {
                    at_secs: 2.5,
                    text: "second".into()
                },
            ]
        );
    }

    #[test]
    fn tesseracts_table_becomes_lines() {
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
                   1\t1\t0\t0\t0\t0\t0\t0\t300\t200\t-1\t\n\
                   5\t1\t1\t1\t1\t1\t28\t30\t40\t20\t96\tOh,\n\
                   5\t1\t1\t1\t1\t2\t70\t30\t30\t20\t95\thi.\n\
                   5\t1\t1\t1\t2\t1\t28\t100\t60\t24\t93\tTyrell\n";
        assert_eq!(
            tsv_lines(tsv),
            [(40.0, "Oh, hi.".to_owned()), (112.0, "Tyrell".to_owned())]
        );
    }

    #[test]
    fn a_page_is_a_valid_png() {
        let (page, _) = lay_out(&[picture(0.0, 10, 10)]);
        let png = page.png().unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    }
}
