//! Numeric `MSG` codes this crate acts on.
//!
//! MakeMKV localizes message text, so behaviour keys off the code, never the
//! wording.
//!
//! Seen in real MakeMKV 2.0.0 output (see `tests/fixtures/makemkv/`):
//! `COPY_COMPLETE`, `OPEN_FAILED` and `SAVING_TO_MKV`. The others are the codes used by the
//! Automatic Ripping Machine project, whose strings are present in the 2.0.0
//! binary, but they have not yet been observed here.

/// "Copy complete. N titles saved."
pub const COPY_COMPLETE: u32 = 5036;
/// "Copy complete. N titles saved, M failed."
pub const COPY_COMPLETE_WITH_FAILURES: u32 = 5037;
/// "Failed to save title N to file F."
pub const TITLE_SAVE_FAILED: u32 = 5003;
/// "Failed to open disc."
pub const OPEN_FAILED: u32 = 5010;
/// This build of MakeMKV is too old and must be updated.
pub const VERSION_TOO_OLD: u32 = 5021;
/// The evaluation period has expired.
pub const EVALUATION_EXPIRED: [u32; 2] = [5052, 5055];

/// Overall-task (`PRGT`) code for the phase of a rip that writes the MKV
/// files. The phases before it only find and open the disc.
pub const SAVING_TO_MKV: u32 = 5024;
