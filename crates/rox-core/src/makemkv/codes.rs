//! Numeric `MSG` codes this crate acts on.
//!
//! MakeMKV localizes message text, so behaviour keys off the code, never the
//! wording.
//!
//! Seen in real MakeMKV 2.0.0 output (see `tests/fixtures/makemkv/`):
//! `COPY_COMPLETE`, `OPEN_FAILED` and `SAVING_TO_MKV`. The others are the codes used by the
//! Automatic Ripping Machine project, whose strings are present in the 2.0.0
//! binary, but they have not yet been observed here.
//!
//! The key and trial codes were read from MakeMKV 2.0.0's own message table:
//! its translation files (`makemkv_*.mo.gz` inside `appdata.tar`) are keyed by
//! code, so `:005073` there is `MSG:5073` here. None has been seen in a real
//! run yet.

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
/// "Evaluation period has expired. [...] You may still use all free
/// functionality without any restrictions." A reminder, not a refusal: what
/// MakeMKV does for nothing still works.
pub const EVALUATION_ENDED: u32 = 5052;
/// "Evaluation period has expired, shareware functionality unavailable."
/// MakeMKV will not do what was asked without a key.
pub const SHAREWARE_UNAVAILABLE: u32 = 5055;
/// "Your temporary key has expired and was removed. Please restart the
/// application." Said once: MakeMKV deletes the key, so the next run starts
/// as an unregistered copy.
pub const KEY_EXPIRED: u32 = 5073;

/// Overall-task (`PRGT`) code for the phase of a rip that writes the MKV
/// files. The phases before it only find and open the disc.
pub const SAVING_TO_MKV: u32 = 5024;

/// Current-task (`PRGC`) code for "Decrypting data", the step of opening a
/// DVD in which MakeMKV works out the disc's keys. It prints nothing while
/// it does, and on some discs that takes minutes: Dodgeball was silent for
/// 470 seconds here (2026-11-18) and then scanned perfectly well.
pub const DECRYPTING_DATA: u32 = 3104;
/// "Backup done" (two wordings, one with a full stop).
pub const BACKUP_DONE: [u32; 2] = [5070, 5081];
/// "Backup failed" (two wordings).
pub const BACKUP_FAILED: [u32; 2] = [5069, 5080];
/// "Backup done but hash check failed for %1 files" (two wordings).
pub const BACKUP_HASH_FAILED: [u32; 2] = [5079, 5082];
