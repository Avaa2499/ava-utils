//! Lists files the user opened recently, with when and in which app.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! Input: the path of the desktop's recent-files list (`recently-used.xbel`), or its
//! text. Output: a list of [`RecentFile`]s, most recently opened first. The list is
//! only read, never changed.

use std::fmt;
use std::io;
use std::path::PathBuf;

/// Seconds since 1970-01-01 00:00:00 UTC.
pub type UnixTime = i64;

/// One file from the recent-files list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecentFile {
    /// The address as written in the list, e.g. `file:///home/me/a%20b.pdf`.
    pub uri: String,
    /// The local path, when the address is a local `file://` one.
    pub path: Option<PathBuf>,
    /// The file type, e.g. `application/pdf`.
    pub mime_type: Option<String>,
    /// When the file was first put in the list.
    pub added: Option<UnixTime>,
    /// When the list entry was last changed.
    pub modified: Option<UnixTime>,
    /// When the file was last visited.
    pub visited: Option<UnixTime>,
    /// The apps that opened it.
    pub apps: Vec<AppUse>,
}

impl RecentFile {
    /// The latest time anything says the file was opened or touched.
    pub fn last_opened(&self) -> Option<UnixTime> {
        self.apps
            .iter()
            .filter_map(|a| a.last_used)
            .chain([self.added, self.modified, self.visited].into_iter().flatten())
            .max()
    }
}

/// One app that opened a file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppUse {
    /// The app's name, e.g. `okular`.
    pub name: String,
    /// The command line it was opened with, e.g. `okular %u`.
    pub exec: Option<String>,
    /// When the app last opened the file.
    pub last_used: Option<UnixTime>,
    /// How many times the app opened the file.
    pub count: u32,
}

/// Why the list could not be read.
#[derive(Debug)]
pub enum RecentFilesError {
    /// The file exists but could not be read.
    Read { path: PathBuf, error: io::Error },
    /// The file is not valid XML.
    Xml { position: u64, reason: String },
}

impl fmt::Display for RecentFilesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, error } => write!(f, "cannot read {}: {error}", path.display()),
            Self::Xml { position, reason } => write!(f, "bad XML at byte {position}: {reason}"),
        }
    }
}

impl std::error::Error for RecentFilesError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { error, .. } => Some(error),
            Self::Xml { .. } => None,
        }
    }
}

