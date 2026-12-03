//! Measures what takes up space. See README.md for the rules.
//!
//! [`run`] walks a folder once, when asked, and gives the size of every folder under it
//! (biggest first) plus how full each drive it touched is. A file with several hard links
//! is counted once. The walk stays on the folder's own drive unless the `cross_drives`
//! setting says to cross into others. Symbolic links are never followed.

use std::collections::HashSet;
use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use au_core::{Ctx, Level};

/// One variant per command in `manifest.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Measure a folder and every folder under it.
    Measure { folder: PathBuf },
}

/// What the measurement found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Response {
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
pub enum Error {
    /// The folder could not be read.
    Folder { path: PathBuf, error: io::Error },
    /// The given path is not a folder.
    NotAFolder(PathBuf),
    /// A setting has a value the crate does not understand.
    BadSetting { name: String, value: String },
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Folder { path, error } => {
                write!(f, "cannot read folder {}: {error}", path.display())
            }
            Error::NotAFolder(path) => write!(f, "not a folder: {}", path.display()),
            Error::BadSetting { name, value } => {
                write!(f, "setting {name} has a bad value: {value:?}")
            }
        }
    }
}

impl std::error::Error for Error {}

/// The crate's one door. Runs only when called; nothing happens in the background.
pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    match request {
        Request::Measure { folder } => {
            let cross_drives = cross_drives(ctx)?;
            measure(&folder, cross_drives, ctx)
        }
    }
}

/// The `cross_drives` setting; the default (manifest.toml) is false.
fn cross_drives(ctx: &dyn Ctx<Response>) -> Result<bool, Error> {
    match ctx.setting("cross_drives") {
        None => Ok(false),
        Some(value) => match value.trim() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(Error::BadSetting {
                name: "cross_drives".to_string(),
                value,
            }),
        },
    }
}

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

/// Measures `folder`, reporting progress once per folder walked.
fn measure(
    folder: &Path,
    cross_drives: bool,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let root_meta = fs::metadata(folder).map_err(|error| Error::Folder {
        path: folder.to_path_buf(),
        error,
    })?;
    if !root_meta.is_dir() {
        return Err(Error::NotAFolder(folder.to_path_buf()));
    }
    let root_entries = fs::read_dir(folder).map_err(|error| Error::Folder {
        path: folder.to_path_buf(),
        error,
    })?;

    let mut usage = Response::default();
    let mut nodes = vec![Node {
        path: folder.to_path_buf(),
        parent: None,
        disk: disk_bytes(&root_meta),
        apparent: root_meta.len(),
    }];
    // Drives reached so far, by device number, with the first folder seen on each.
    let mut drives: Vec<(u64, PathBuf)> = vec![(root_meta.dev(), folder.to_path_buf())];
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
        ctx.progress();
        let entries = match first_entries.take() {
            Some(entries) => entries,
            None => match fs::read_dir(&nodes[index].path) {
                Ok(entries) => entries,
                Err(e) => {
                    let path = nodes[index].path.clone();
                    unreadable(&mut usage, ctx, path, e);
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
                    unreadable(&mut usage, ctx, path, e);
                    continue;
                }
            };
            let path = entry.path();
            match fs::symlink_metadata(&path) {
                Ok(meta) => children.push((path, meta)),
                Err(e) => unreadable(&mut usage, ctx, path, e),
            }
        }
        // Sorted, so which hard link is counted where does not depend on disk order.
        children.sort_by(|a, b| a.0.cmp(&b.0));

        for (path, meta) in children {
            if meta.is_dir() {
                if meta.dev() != root_meta.dev() && !cross_drives {
                    ctx.log(
                        Level::Info,
                        &format!("not crossing into another drive: {}", path.display()),
                    );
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
            Err(e) => unreadable(&mut usage, ctx, path, e),
        }
    }
    Ok(usage)
}

/// Notes a place that could not be read, in the result and in the log.
fn unreadable(usage: &mut Response, ctx: &mut dyn Ctx<Response>, path: PathBuf, e: io::Error) {
    ctx.log(
        Level::Yellow,
        &format!("cannot read {}: {e}", path.display()),
    );
    usage.unreadable.push(Unreadable {
        path,
        error: e.to_string(),
    });
}

/// How full the drive holding `path` is.
fn drive_fill(path: &Path) -> io::Result<DriveFill> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use au_core::TestCtx;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A temporary folder that is removed when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> TempDir {
            static COUNT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "disk-usage-test-{}-{}",
                std::process::id(),
                COUNT.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }
        fn file(&self, rel: &str, bytes: usize) -> PathBuf {
            let path = self.0.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create parent");
            }
            fs::write(&path, vec![b'x'; bytes]).expect("write file");
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A test context whose data folder is its own temp folder, outside the measured one.
    fn ctx() -> (TempDir, TestCtx<Response>) {
        let data = TempDir::new();
        let ctx = TestCtx::new(data.0.clone());
        (data, ctx)
    }

    fn measure_in(dir: &TempDir, ctx: &mut TestCtx<Response>) -> Result<Response, Error> {
        run(
            Request::Measure {
                folder: dir.0.clone(),
            },
            ctx,
        )
    }

    fn measure_ok(dir: &TempDir) -> Response {
        let (_data, mut ctx) = ctx();
        measure_in(dir, &mut ctx).expect("measure runs")
    }

    fn size_of<'a>(usage: &'a Response, path: &Path) -> &'a FolderSize {
        usage
            .folders
            .iter()
            .find(|f| f.path == path)
            .expect("folder listed")
    }

    #[test]
    fn every_folder_is_listed_with_totals_biggest_first() {
        let dir = TempDir::new();
        dir.file("top.bin", 10);
        dir.file("a/one.bin", 100_000);
        dir.file("a/deep/two.bin", 50_000);
        dir.file("b/three.bin", 1_000);
        let usage = measure_ok(&dir);

        let paths: Vec<_> = usage.folders.iter().map(|f| f.path.clone()).collect();
        assert_eq!(paths.len(), 4);
        assert_eq!(paths[0], dir.0);
        assert_eq!(paths[1], dir.0.join("a"));

        let a = size_of(&usage, &dir.0.join("a"));
        let deep = size_of(&usage, &dir.0.join("a/deep"));
        let root = size_of(&usage, &dir.0);
        assert!(a.apparent_bytes >= 150_000);
        assert!(deep.apparent_bytes >= 50_000 && deep.apparent_bytes < 150_000);
        assert!(root.apparent_bytes >= 151_010);
        assert!(root.disk_bytes >= a.disk_bytes);
        for pair in usage.folders.windows(2) {
            assert!(pair[0].disk_bytes >= pair[1].disk_bytes);
        }
    }

    #[test]
    fn progress_is_reported_once_per_folder() {
        let dir = TempDir::new();
        dir.file("a/b/c/x", 1);
        dir.file("d/y", 1);
        let (_data, mut ctx) = ctx();
        let usage = measure_in(&dir, &mut ctx).expect("measure runs");
        assert_eq!(usage.folders.len(), 5);
        assert_eq!(ctx.progress_calls, 5);
        assert!(ctx.logs.is_empty());
        assert!(ctx.emitted.is_empty());
    }

    #[test]
    fn a_hard_linked_file_is_counted_once() {
        let dir = TempDir::new();
        let original = dir.file("a/big.bin", 200_000);
        fs::create_dir_all(dir.0.join("b")).expect("mkdir");
        fs::hard_link(&original, dir.0.join("b/same.bin")).expect("hard link");
        fs::hard_link(&original, dir.0.join("a/again.bin")).expect("hard link");
        let usage = measure_ok(&dir);
        let a = size_of(&usage, &dir.0.join("a"));
        let b = size_of(&usage, &dir.0.join("b"));
        let root = size_of(&usage, &dir.0);
        // Counted in the first folder reached, and nowhere else.
        assert!(a.apparent_bytes >= 200_000 && a.apparent_bytes < 400_000);
        assert!(b.apparent_bytes < 200_000);
        assert!(root.apparent_bytes < 400_000);
    }

    #[test]
    fn links_are_not_followed() {
        let dir = TempDir::new();
        dir.file("real/big.bin", 100_000);
        symlink(dir.0.join("real"), dir.0.join("link-to-real")).expect("link");
        symlink(&dir.0, dir.0.join("loop")).expect("link");
        let usage = measure_ok(&dir);
        assert_eq!(usage.folders.len(), 2);
        assert!(size_of(&usage, &dir.0).apparent_bytes < 200_000);
    }

    #[test]
    fn the_drive_it_walked_is_reported() {
        let dir = TempDir::new();
        dir.file("x", 1);
        let usage = measure_ok(&dir);
        assert_eq!(usage.drives.len(), 1);
        let drive = &usage.drives[0];
        assert_eq!(drive.path, dir.0);
        assert!(drive.total_bytes > 0);
        assert!(drive.used_bytes <= drive.total_bytes);
        assert!(drive.available_bytes <= drive.total_bytes);
        assert!(usage.skipped_mounts.is_empty());
    }

    #[test]
    fn an_empty_folder_is_listed() {
        let dir = TempDir::new();
        fs::create_dir(dir.0.join("empty")).expect("mkdir");
        let usage = measure_ok(&dir);
        let own = fs::metadata(dir.0.join("empty")).expect("stat").len();
        assert_eq!(size_of(&usage, &dir.0.join("empty")).apparent_bytes, own);
    }

    #[test]
    fn an_unreadable_folder_is_listed_and_logged() {
        let dir = TempDir::new();
        dir.file("locked/secret", 10);
        let locked = dir.0.join("locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("chmod");
        // Root can read anything; then there is nothing to check.
        let readable_anyway = fs::read_dir(&locked).is_ok();
        let (_data, mut ctx) = ctx();
        let usage = measure_in(&dir, &mut ctx);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("chmod back");
        let usage = usage.expect("measure runs");
        if readable_anyway {
            return;
        }
        assert_eq!(usage.unreadable.len(), 1);
        assert_eq!(usage.unreadable[0].path, locked);
        assert_eq!(ctx.logs.len(), 1);
        assert_eq!(ctx.logs[0].level, Level::Yellow);
        assert!(ctx.logs[0].message.contains("locked"));
    }

    #[test]
    fn cross_drives_setting_is_read() {
        let dir = TempDir::new();
        dir.file("x", 1);
        for value in ["true", "false"] {
            let (_data, ctx) = ctx();
            let mut ctx = ctx.with_setting("cross_drives", value);
            assert!(measure_in(&dir, &mut ctx).is_ok());
        }
        let (_data, ctx) = ctx();
        let mut ctx = ctx.with_setting("cross_drives", "maybe");
        match measure_in(&dir, &mut ctx) {
            Err(Error::BadSetting { name, value }) => {
                assert_eq!(name, "cross_drives");
                assert_eq!(value, "maybe");
            }
            other => panic!("expected BadSetting, got {other:?}"),
        }
        assert_eq!(ctx.progress_calls, 0);
    }

    #[test]
    fn missing_folder_or_file_is_an_error() {
        let dir = TempDir::new();
        let file = dir.file("f", 1);
        let (_data, mut ctx) = ctx();
        let missing = Request::Measure {
            folder: dir.0.join("nope"),
        };
        let err = run(missing, &mut ctx).unwrap_err();
        assert!(matches!(err, Error::Folder { .. }));
        assert!(err.to_string().contains("nope"));
        let not_dir = Request::Measure { folder: file };
        assert!(matches!(run(not_dir, &mut ctx), Err(Error::NotAFolder(_))));
    }

    #[test]
    fn drive_fill_of_a_missing_path_is_an_error() {
        let dir = TempDir::new();
        assert!(drive_fill(&dir.0.join("nope")).is_err());
    }
}
