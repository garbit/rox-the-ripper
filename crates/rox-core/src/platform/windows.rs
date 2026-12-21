//! Opening the tray on Windows.
//!
//! Windows has no command for it, so the drive is asked directly: its volume
//! (`\\.\D:`) is opened and sent the requests Explorer's own Eject sends.
//! These calls wait for the drive, so they are made off the async runtime.

use std::ffi::c_void;
use std::io;
use std::ptr;

use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW, GetLogicalDrives, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, IOCTL_STORAGE_EJECT_MEDIA,
    IOCTL_STORAGE_MEDIA_REMOVAL, PREVENT_MEDIA_REMOVAL,
};
use windows_sys::Win32::System::WindowsProgramming::DRIVE_CDROM;

/// The letters of the disc drives connected, in order. A disc image opened in
/// Windows counts as one.
pub fn disc_drives() -> Vec<char> {
    // SAFETY: takes nothing and returns one bit for each letter in use.
    #[allow(unsafe_code)]
    let in_use = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(|(bit, _)| in_use & (1 << bit) != 0)
        .map(|(_, letter)| letter)
        .filter(|letter| is_disc_drive(*letter))
        .collect()
}

/// Open the tray of the drive with this letter, waiting until it has moved.
/// The error says why the drive would not.
pub fn open_tray(letter: char) -> Result<(), String> {
    // Never anything but a disc drive: the requests below would just as
    // readily take a hard disk or a memory stick away from what is using it.
    if !letter.is_ascii_alphabetic() || !is_disc_drive(letter) {
        return Err(format!("{letter}: is not a disc drive"));
    }
    let volume = Volume::open(letter).map_err(|error| format!("{letter}: {error}"))?;
    // When nothing else has the disc open, Windows is told it is going, as
    // its own Eject does, and a door lock is taken off: it can only be one a
    // program left behind. When something has the disc open the door is left
    // as it is, so the drive opens as its button would: not for a program
    // that has locked it.
    if volume.request(FSCTL_LOCK_VOLUME, None).is_ok() {
        let _ = volume.request(FSCTL_DISMOUNT_VOLUME, None);
        let unlocked = PREVENT_MEDIA_REMOVAL {
            PreventMediaRemoval: 0,
        };
        let _ = volume.request(IOCTL_STORAGE_MEDIA_REMOVAL, Some(&unlocked));
    }
    volume
        .request(IOCTL_STORAGE_EJECT_MEDIA, None)
        .map_err(|error| format!("{letter}: {error}"))
}

/// Open the tray when no drive was named: of the only disc drive there is.
/// With several there is no telling which was meant, and one may be mid-rip
/// or be a disc image somebody has open, so none is touched.
pub fn open_only_tray() -> Result<(), String> {
    match disc_drives()[..] {
        [] => Err("no disc drive was found".to_owned()),
        [only] => open_tray(only),
        ref several => {
            let letters: Vec<String> = several.iter().map(|l| format!("{l}:")).collect();
            Err(format!(
                "there is more than one disc drive ({}) and none was named",
                letters.join(", ")
            ))
        }
    }
}

/// Whether Windows counts the drive with this letter as a disc drive.
fn is_disc_drive(letter: char) -> bool {
    let root = wide(&format!(r"{letter}:\"));
    // SAFETY: `root` is a NUL-terminated UTF-16 string that outlives the call.
    #[allow(unsafe_code)]
    let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
    kind == DRIVE_CDROM
}

/// A drive's volume, open for sending it requests. Nothing is read from it.
struct Volume(HANDLE);

impl Volume {
    fn open(letter: char) -> io::Result<Self> {
        let path = wide(&format!(r"\\.\{letter}:"));
        // SAFETY: `path` is a NUL-terminated UTF-16 string that outlives the
        // call, and the function takes null for the two optional arguments.
        #[allow(unsafe_code)]
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    /// Send the drive a request that gives nothing back, with what it needs
    /// to be told (if anything).
    fn request(&self, code: u32, told: Option<&PREVENT_MEDIA_REMOVAL>) -> io::Result<()> {
        let (input, size) = match told {
            Some(told) => (
                ptr::from_ref(told).cast::<c_void>(),
                size_of::<PREVENT_MEDIA_REMOVAL>() as u32,
            ),
            None => (ptr::null(), 0),
        };
        let mut returned = 0u32;
        // SAFETY: the handle is open for as long as `self` lives; `input` is
        // null or points at `size` readable bytes; there is no output buffer;
        // `returned` is writable; and the handle was not opened for
        // overlapped use, so that argument is null.
        #[allow(unsafe_code)]
        let done = unsafe {
            DeviceIoControl(
                self.0,
                code,
                input,
                size,
                ptr::null_mut(),
                0,
                &mut returned,
                ptr::null_mut(),
            )
        };
        if done == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Volume {
    fn drop(&mut self) {
        // SAFETY: the handle came from `CreateFileW` and is closed only here.
        #[allow(unsafe_code)]
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// `text` as Windows takes it: UTF-16 with a NUL at the end.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}
