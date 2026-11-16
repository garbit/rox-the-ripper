//! Attribute ids used in `CINFO`, `TINFO` and `SINFO` lines.
//!
//! Values are from `apdefs.h` in MakeMKV's open-source package
//! (`AP_ItemAttributeId`). Only the ones this crate reads are listed.

pub const TYPE: u32 = 1;
pub const NAME: u32 = 2;
pub const LANG_CODE: u32 = 3;
pub const LANG_NAME: u32 = 4;
pub const CODEC_ID: u32 = 5;
pub const CODEC_SHORT: u32 = 6;
pub const CHAPTER_COUNT: u32 = 8;
pub const DURATION: u32 = 9;
pub const DISK_SIZE_BYTES: u32 = 11;
pub const AUDIO_CHANNELS: u32 = 14;
pub const SOURCE_FILE_NAME: u32 = 16;
pub const VIDEO_SIZE: u32 = 19;
pub const VIDEO_ASPECT_RATIO: u32 = 20;
pub const VIDEO_FRAME_RATE: u32 = 21;
pub const ORIGINAL_TITLE_ID: u32 = 24;
pub const SEGMENTS_COUNT: u32 = 25;
pub const SEGMENTS_MAP: u32 = 26;
pub const OUTPUT_FILE_NAME: u32 = 27;
pub const VOLUME_NAME: u32 = 32;
