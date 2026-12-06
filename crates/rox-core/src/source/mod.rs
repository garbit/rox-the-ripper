//! Where titles come from: a disc in the drive, or a folder of earlier rips.
//! Both are reduced to the same facts so one set of logic identifies them.

pub mod disc;
pub mod folder;

pub use disc::title_facts;
pub use folder::{FolderItem, FolderScan, MediaFile, scan_folder, scan_folder_with};
