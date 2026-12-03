//! Measure directory trees and report the capacity of mounted filesystems.

use au_core::{Ctx, Level};
use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat, fstat, open, openat, statat};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

mod mounts;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Measure { folder: PathBuf },
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub folders: Vec<FolderSize>,
    pub drives: Vec<DriveFill>,
    pub skipped: Vec<Skipped>,
    /// A stop request ended the measurement before all results were collected.
    pub stopped: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderSize {
    pub path: PathBuf,
    /// Sum of regular file lengths in this subtree, including nested folders.
    pub bytes: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveFill {
    pub mount_point: PathBuf,
    pub total_bytes: u64,
    pub used_bytes: u64,
    /// Space available to an unprivileged user.
    pub available_bytes: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    Io { path: PathBuf, source: io::Error },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::InvalidSetting { .. } => None,
        }
    }
}

fn at(path: &Path, error: impl Into<io::Error>) -> Error {
    Error::Io {
        path: path.into(),
        source: error.into(),
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let mut response = Response::default();
    clean_temps(ctx, &mut response);

    let cross_drives = match ctx.setting("cross_drives").as_deref() {
        None | Some("false") => false,
        Some("true") => true,
        Some(value) => {
            return Err(Error::InvalidSetting {
                name: "cross_drives",
                value: value.into(),
            });
        }
    };
    let table = ctx
        .setting("mountinfo_path")
        .unwrap_or_else(|| "/proc/self/mountinfo".into());
    let table_path = Path::new(&table);
    if !table_path.is_absolute() || table.contains('\0') {
        return Err(Error::InvalidSetting {
            name: "mountinfo_path",
            value: table,
        });
    }

    if !ctx.stopping() {
        let Request::Measure { folder } = request;
        let root = fs::canonicalize(&folder).map_err(|error| at(&folder, error))?;
        let fd = open(&root, DIRECTORY_FLAGS, Mode::empty()).map_err(|error| at(&root, error))?;
        let stat = fstat(&fd).map_err(|error| at(&root, error))?;
        let mounts = mounts::read(table_path, ctx, &mut response)?;
        walk(
            root,
            fd,
            &stat,
            (!cross_drives).then_some(&mounts),
            ctx,
            &mut response,
        )?;
        mounts::fill(mounts, ctx, &mut response);
    }

    response.stopped = ctx.stopping();
    response
        .folders
        .sort_unstable_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    Ok(response)
}

fn skip(
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
    path: &Path,
    reason: impl fmt::Display,
) {
    let reason = reason.to_string();
    ctx.log(
        Level::Yellow,
        &format!("Skipped {}: {reason}", path.display()),
    );
    response.skipped.push(Skipped {
        path: path.into(),
        reason,
    });
}

fn clean_temps(ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    let folder = ctx.data_dir().to_path_buf();
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) => {
            skip(ctx, response, &folder, error);
            return;
        }
    };
    let now = SystemTime::now();
    for entry in entries {
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        let result = (|| -> io::Result<Option<PathBuf>> {
            let entry = entry?;
            let name = entry.file_name();
            let is_temp = name.as_bytes().strip_prefix(b".").is_some_and(|name| {
                name.windows(5)
                    .enumerate()
                    .any(|(index, part)| part == b".tmp-" && index > 0 && index + 5 < name.len())
            });
            if is_temp && entry.file_type()?.is_file() {
                let modified = entry.metadata()?.modified()?;
                if now
                    .duration_since(modified)
                    .is_ok_and(|age| age > Duration::from_secs(3_600))
                {
                    let path = entry.path();
                    match fs::remove_file(&path) {
                        Ok(()) => return Ok(Some(path)),
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error),
                    }
                }
            }
            Ok(None)
        })();
        match result {
            Ok(Some(path)) => ctx.log(
                Level::Info,
                &format!("Removed old temp file {}", path.display()),
            ),
            Ok(None) => {}
            Err(error) => skip(ctx, response, &folder, error),
        }
    }
}

const DIRECTORY_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

type Identity = (u64, u64);

fn identity(stat: &Stat) -> Identity {
    (stat.st_dev, stat.st_ino)
}

struct Folder {
    fd: OwnedFd,
    path: PathBuf,
    names: std::vec::IntoIter<OsString>,
    identity: Identity,
    bytes: u64,
}

impl Folder {
    fn read(
        fd: OwnedFd,
        path: PathBuf,
        stat: &Stat,
        ctx: &mut dyn Ctx<Response>,
        response: &mut Response,
    ) -> rustix::io::Result<Self> {
        let mut names = Vec::new();
        for entry in Dir::read_from(&fd)? {
            if ctx.stopping() {
                break;
            }
            match entry {
                Ok(entry) => {
                    let name = entry.file_name().to_bytes();
                    if name != b"." && name != b".." {
                        ctx.progress();
                        names.push(OsString::from_vec(name.to_vec()));
                    }
                }
                Err(error) => skip(ctx, response, &path, error),
            }
        }
        // A hard link contributes to the first name visited in this order.
        names.sort_unstable();
        Ok(Self {
            fd,
            path,
            names: names.into_iter(),
            identity: identity(stat),
            bytes: 0,
        })
    }
}

fn open_child(parent: impl AsFd, name: &OsStr) -> rustix::io::Result<(OwnedFd, Stat)> {
    let fd = openat(parent, name, DIRECTORY_FLAGS, Mode::empty())?;
    let stat = fstat(&fd)?;
    Ok((fd, stat))
}

fn walk(
    root: PathBuf,
    fd: OwnedFd,
    stat: &Stat,
    boundaries: Option<&mounts::Table>,
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
) -> Result<(), Error> {
    if ctx.stopping() {
        return Ok(());
    }
    let first =
        Folder::read(fd, root.clone(), stat, ctx, response).map_err(|error| at(&root, error))?;
    let mut stack = vec![first];
    let mut ancestors = HashSet::from([identity(stat)]);
    let mut hard_links = HashSet::new();

    while let Some(folder) = stack.last_mut() {
        let Some(name) = (if ctx.stopping() {
            None
        } else {
            folder.names.next()
        }) else {
            if let Some(folder) = stack.pop() {
                ancestors.remove(&folder.identity);
                if let Some(parent) = stack.last_mut() {
                    add_size(parent, folder.bytes)?;
                }
                response.folders.push(FolderSize {
                    path: folder.path,
                    bytes: folder.bytes,
                });
            }
            continue;
        };
        ctx.progress();
        let path = folder.path.join(&name);
        if boundaries.is_some_and(|mounts| mounts.contains_key(&path)) {
            skip(ctx, response, &path, "mount boundary");
            continue;
        }
        let entry = match statat(&folder.fd, &name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(entry) => entry,
            Err(error) => {
                skip(ctx, response, &path, error);
                continue;
            }
        };
        if boundaries.is_some() && entry.st_dev != stat.st_dev {
            skip(ctx, response, &path, "different filesystem");
            continue;
        }

        match FileType::from_raw_mode(entry.st_mode) {
            FileType::RegularFile => {
                if entry.st_nlink <= 1 || hard_links.insert(identity(&entry)) {
                    let bytes = u64::try_from(entry.st_size)
                        .map_err(|error| at(&path, io::Error::other(error)))?;
                    add_size(folder, bytes)?;
                }
            }
            FileType::Directory => {
                let child = open_child(&folder.fd, &name).and_then(|(fd, opened)| {
                    if identity(&opened) != identity(&entry) {
                        return Err(rustix::io::Errno::STALE);
                    }
                    if ancestors.contains(&identity(&opened)) {
                        return Err(rustix::io::Errno::LOOP);
                    }
                    Folder::read(fd, path.clone(), &opened, ctx, response)
                });
                match child {
                    Ok(child) => {
                        ancestors.insert(child.identity);
                        stack.push(child);
                    }
                    Err(error) => skip(ctx, response, &path, error),
                }
            }
            FileType::Symlink => skip(ctx, response, &path, "symbolic link"),
            _ => skip(ctx, response, &path, "special file"),
        }
    }
    Ok(())
}

fn add_size(folder: &mut Folder, bytes: u64) -> Result<(), Error> {
    folder.bytes = folder.bytes.checked_add(bytes).ok_or_else(|| {
        at(
            &folder.path,
            io::Error::other("folder size exceeds 64 bits"),
        )
    })?;
    Ok(())
}
