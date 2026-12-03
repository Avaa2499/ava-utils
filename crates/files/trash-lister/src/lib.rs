//! Lists what is in the trash and when each item was deleted.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! It reads trash folders laid out as the freedesktop.org trash spec says (as KDE uses):
//! each trash folder has `files/` (the trashed items) and `info/` (one `.trashinfo` file
//! per item, with its original path and deletion date). It only reads; nothing is
//! restored, moved or removed.

use std::path::PathBuf;

/// Where to look. Every location comes in from the caller; nothing is guessed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The home trash folder, normally `$XDG_DATA_HOME/Trash` (`~/.local/share/Trash`).
    pub home_trash: Option<PathBuf>,
    /// The top folder of every drive to check, such as `/media/usb` or `/`. Each is
    /// checked for `.Trash/<uid>` and `.Trash-<uid>`.
    pub drive_roots: Vec<PathBuf>,
    /// The user id whose trash to list. Per-drive trash folders are named after it.
    pub uid: u32,
}

/// Everything found in the trash.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    /// The trashed items, oldest deletion first; items without a date come last.
    pub items: Vec<TrashItem>,
    /// Things that looked wrong. The listing goes on past each of them.
    pub problems: Vec<Problem>,
}

/// One item in the trash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashItem {
    /// The trash folder it is in (the one holding `files/` and `info/`).
    pub trash: PathBuf,
    /// Where it is now, inside the trash folder's `files/`.
    pub path: PathBuf,
    /// Where it was before it was deleted. `None` if its info file is missing or broken.
    /// For a per-drive trash a relative path is joined to the drive's top folder; in the
    /// home trash it is kept as written.
    pub original_path: Option<PathBuf>,
    /// When it was deleted. `None` if its info file is missing or broken.
    pub deleted_at: Option<DeletionDate>,
    /// True if the item is a folder.
    pub is_dir: bool,
}

/// A deletion date as the trash stores it: local time, with no time zone. Dates compare
/// in time order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeletionDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// Something that looked wrong while listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub path: PathBuf,
    pub kind: ProblemKind,
}

/// What looked wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProblemKind {
    /// A folder or file could not be read.
    Unreadable(String),
    /// An item in `files/` has no info file. It is still listed, without date or origin.
    MissingInfo,
    /// An info file could not be understood. The item is still listed.
    BadInfo(String),
    /// An info file whose item is gone from `files/`. It is not listed.
    InfoWithoutItem,
    /// A drive's `.Trash` folder failed the spec's safety checks (it must be a real
    /// folder, not a link, with the sticky bit set), so it was not read.
    UnsafeTrashFolder(String),
}
