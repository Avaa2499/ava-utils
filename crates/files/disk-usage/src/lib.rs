//! Measures what takes up space.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! [`measure`] walks a folder once, when called, and gives the size of every folder under
//! it (biggest first) plus how full each drive it touched is. A file with several hard
//! links is counted once. The walk stays on the folder's own drive unless the request
//! says to cross into others. Symbolic links are never followed.

use std::collections::HashSet;
use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// What to measure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The folder to measure.
    pub folder: PathBuf,
    /// When false (the safe default), folders on other drives, such as a mounted network
    /// share, are skipped and listed in [`Usage::skipped_mounts`].
    pub cross_drives: bool,
}

/// What the measurement found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    /// Every folder under the requested one (itself included), biggest first. Each size
    /// includes everything below that folder.
    pub folders: Vec<FolderSize>,
    /// How full each drive the walk touched is, in the order the walk reached them.
    pub drives: Vec<DriveFill>,
    /// Folders on another drive that were not entered because crossing was not asked for.
    pub skipped_mounts: Vec<PathBuf>,
    /// Places that could not be read; sizes above them may be too small.
    pub unreadable: Vec<Unreadable>,
}

/// The size of one folder, including everything below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderSize {
    pub path: PathBuf,
    /// Space actually used on the drive (allocated blocks). This is what frees up when the
    /// folder is deleted, and what the list is sorted by.
    pub disk_bytes: u64,
    /// The sum of the entry lengths.
    pub apparent_bytes: u64,
}

/// How full one drive is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveFill {
    /// The first folder the walk reached on this drive (the requested folder, or a mount
    /// point under it).
    pub path: PathBuf,
    /// The drive's size.
    pub total_bytes: u64,
    /// Space in use.
    pub used_bytes: u64,
    /// Space a normal user can still write to.
    pub available_bytes: u64,
}

/// A place that could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable {
    pub path: PathBuf,
    pub error: String,
}

/// Why a measurement could not run at all.
#[derive(Debug)]
pub enum UsageError {
    /// The folder could not be read.
    Folder { path: PathBuf, error: io::Error },
    /// The given path is not a folder.
    NotAFolder(PathBuf),
}

impl std::fmt::Display for UsageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UsageError::Folder { path, error } => {
                write!(f, "cannot read folder {}: {error}", path.display())
            }
            UsageError::NotAFolder(path) => write!(f, "not a folder: {}", path.display()),
        }
    }
}

impl std::error::Error for UsageError {}

/// One folder seen during the walk.
struct Node {
    path: PathBuf,
    parent: Option<usize>,
    disk: u64,
    apparent: u64,
}

/// Space a file system entry takes on the drive: its allocated 512-byte blocks.
fn disk_bytes(meta: &fs::Metadata) -> u64 {
    meta.blocks().saturating_mul(512)
}

/// Measures `request.folder`. Runs only when called; nothing happens in the background.
pub fn measure(request: &Request) -> Result<Usage, UsageError> {
    let root_meta = fs::metadata(&request.folder).map_err(|error| UsageError::Folder {
        path: request.folder.clone(),
        error,
    })?;
    if !root_meta.is_dir() {
        return Err(UsageError::NotAFolder(request.folder.clone()));
    }
    let root_entries = fs::read_dir(&request.folder).map_err(|error| UsageError::Folder {
        path: request.folder.clone(),
        error,
    })?;

    let mut usage = Usage::default();
    let mut nodes = vec![Node {
        path: request.folder.clone(),
        parent: None,
        disk: disk_bytes(&root_meta),
        apparent: root_meta.len(),
    }];
    // Drives reached so far, by device number, with the first folder seen on each.
    let mut drives: Vec<(u64, PathBuf)> = vec![(root_meta.dev(), request.folder.clone())];
    // Hard-linked files already counted, and folders already walked (a bind mount can
    // show the same folder twice).
    let mut seen_files: HashSet<(u64, u64)> = HashSet::new();
    let mut seen_dirs: HashSet<(u64, u64)> = HashSet::from([(root_meta.dev(), root_meta.ino())]);

    // Breadth first: every folder comes after its parent in `nodes`.
    let mut next = 0;
    let mut first_entries = Some(root_entries);
    while next < nodes.len() {
        let index = next;
        next += 1;
        let entries = match first_entries.take() {
            Some(entries) => entries,
            None => match fs::read_dir(&nodes[index].path) {
                Ok(entries) => entries,
                Err(e) => {
                    let path = nodes[index].path.clone();
                    usage.unreadable.push(Unreadable {
                        path,
                        error: e.to_string(),
                    });
                    continue;
                }
            },
        };
        let mut children: Vec<(PathBuf, fs::Metadata)> = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    let path = nodes[index].path.clone();
                    usage.unreadable.push(Unreadable {
                        path,
                        error: e.to_string(),
                    });
                    continue;
                }
            };
            let path = entry.path();
            match fs::symlink_metadata(&path) {
                Ok(meta) => children.push((path, meta)),
                Err(e) => usage.unreadable.push(Unreadable {
                    path,
                    error: e.to_string(),
                }),
            }
        }
        // Sorted, so which hard link is counted where does not depend on disk order.
        children.sort_by(|a, b| a.0.cmp(&b.0));

        for (path, meta) in children {
            if meta.is_dir() {
                if meta.dev() != root_meta.dev() && !request.cross_drives {
                    usage.skipped_mounts.push(path);
                    continue;
                }
                if !seen_dirs.insert((meta.dev(), meta.ino())) {
                    continue;
                }
                if !drives.iter().any(|(dev, _)| *dev == meta.dev()) {
                    drives.push((meta.dev(), path.clone()));
                }
                nodes.push(Node {
                    path,
                    parent: Some(index),
                    disk: disk_bytes(&meta),
                    apparent: meta.len(),
                });
            } else {
                if meta.nlink() > 1 && !seen_files.insert((meta.dev(), meta.ino())) {
                    continue;
                }
                nodes[index].disk += disk_bytes(&meta);
                nodes[index].apparent += meta.len();
            }
        }
    }

    // Children come after parents, so adding from the back up gives each folder its total.
    for index in (1..nodes.len()).rev() {
        if let Some(parent) = nodes[index].parent {
            let (disk, apparent) = (nodes[index].disk, nodes[index].apparent);
            nodes[parent].disk += disk;
            nodes[parent].apparent += apparent;
        }
    }

    usage.folders = nodes
        .into_iter()
        .map(|n| FolderSize {
            path: n.path,
            disk_bytes: n.disk,
            apparent_bytes: n.apparent,
        })
        .collect();
    usage.folders.sort_by(|a, b| {
        b.disk_bytes
            .cmp(&a.disk_bytes)
            .then_with(|| b.apparent_bytes.cmp(&a.apparent_bytes))
            .then_with(|| a.path.cmp(&b.path))
    });

    for (_, path) in drives {
        match drive_fill(&path) {
            Ok(fill) => usage.drives.push(fill),
            Err(e) => usage.unreadable.push(Unreadable {
                path,
                error: e.to_string(),
            }),
        }
    }
    Ok(usage)
}

/// How full the drive holding `path` is.
pub fn drive_fill(path: &Path) -> io::Result<DriveFill> {
    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
    // SAFETY: statvfs is a plain C struct of integers, for which all zero bytes is valid.
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_path` is a valid NUL-terminated string and `stats` is a valid, writable
    // statvfs struct that lives for the whole call.
    let result = unsafe { libc::statvfs(c_path.as_ptr(), &mut stats) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    let block = stats.f_frsize as u64;
    let total = (stats.f_blocks as u64).saturating_mul(block);
    let free = (stats.f_bfree as u64).saturating_mul(block);
    let available = (stats.f_bavail as u64).saturating_mul(block);
    Ok(DriveFill {
        path: path.to_path_buf(),
        total_bytes: total,
        used_bytes: total.saturating_sub(free),
        available_bytes: available,
    })
}
