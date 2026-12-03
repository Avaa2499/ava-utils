//! List items in freedesktop trash directories.

use au_core::{Ctx, Level};
use jiff::{civil::DateTime, tz::TimeZone};
use rustix::fs::{Mode, OFlags, open};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::env;
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::os::unix::{ffi::OsStringExt, fs::MetadataExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    List,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub items: Vec<TrashItem>,
    pub unreadable: Vec<Unreadable>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashItem {
    pub trashed_path: PathBuf,
    pub original_path: PathBuf,
    pub deleted_ms: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unreadable {
    pub path: PathBuf,
    pub error: String,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    LocalTimeZone(jiff::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::LocalTimeZone(error) => write!(f, "cannot read local time zone: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::LocalTimeZone(error) => Some(error),
            Self::InvalidSetting { .. } => None,
        }
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    match request {
        Request::List => list(ctx),
    }
}

fn list(ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let mut response = Response::default();
    clean_temps(ctx, &mut response);

    let home = setting(ctx, "home_trash", "auto");
    let home = match home.as_str() {
        "auto" => home_trash(),
        "" => None,
        _ => Some(absolute("home_trash", &home)?),
    };
    let drives = setting(ctx, "drives", "auto");
    let mountinfo = absolute(
        "mountinfo",
        &setting(ctx, "mountinfo", "/proc/self/mountinfo"),
    )?;
    let roots = match drives.as_str() {
        "auto" | "" => BTreeSet::new(),
        _ => drives
            .split(':')
            .map(|drive| absolute("drives", drive).map_err(|_| bad_setting("drives", &drives)))
            .collect::<Result<_, _>>()?,
    };
    let zone = setting(ctx, "timezone", "auto");
    let zone = if zone == "auto" {
        TimeZone::try_system().map_err(Error::LocalTimeZone)?
    } else {
        TimeZone::get(&zone).map_err(|_| bad_setting("timezone", &zone))?
    };

    let mut scan = Scan {
        ctx,
        response,
        zone,
        seen: BTreeSet::new(),
    };
    if let Some(home) = home {
        let base = home.parent().unwrap_or(&home);
        scan.trash(&home, base);
    }
    let roots = if drives == "auto" {
        scan.mounts(&mountinfo)
    } else {
        roots
    };
    let uid = rustix::process::getuid().as_raw();
    for root in roots {
        if scan.ctx.stopping() {
            break;
        }
        scan.ctx.progress();
        let shared = root.join(".Trash");
        match directory(&shared) {
            Ok(Some(metadata)) if metadata.mode() & 0o1000 != 0 => {
                scan.trash(&shared.join(uid.to_string()), &root);
            }
            Ok(Some(_)) => scan.warn(&shared, "shared trash lacks the sticky bit"),
            Ok(None) => {}
            Err(error) => scan.warn(&shared, error),
        }
        scan.trash(&root.join(format!(".Trash-{uid}")), &root);
    }
    scan.response
        .items
        .sort_by(|a, b| a.trashed_path.cmp(&b.trashed_path));
    scan.response
        .unreadable
        .sort_by(|a, b| (&a.path, &a.error).cmp(&(&b.path, &b.error)));
    Ok(scan.response)
}

fn setting(ctx: &dyn Ctx<Response>, name: &str, default: &str) -> String {
    ctx.setting(name).unwrap_or_else(|| default.into())
}

fn bad_setting(name: &'static str, value: &str) -> Error {
    Error::InvalidSetting {
        name,
        value: value.into(),
    }
}

fn absolute(name: &'static str, value: &str) -> Result<PathBuf, Error> {
    let path = Path::new(value);
    if !path.is_absolute() || value.contains('\0') {
        return Err(bad_setting(name, value));
    }
    Ok(path.into())
}

fn home_trash() -> Option<PathBuf> {
    let absolute_env = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    absolute_env("XDG_DATA_HOME")
        .or_else(|| absolute_env("HOME").map(|home| home.join(".local/share")))
        .map(|data| data.join("Trash"))
}

fn directory(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(Some(metadata)),
        Ok(_) => Err(invalid("expected a directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

struct Scan<'a> {
    ctx: &'a mut dyn Ctx<Response>,
    response: Response,
    zone: TimeZone,
    seen: BTreeSet<(u64, u64)>,
}

impl Scan<'_> {
    fn warn(&mut self, path: &Path, error: impl fmt::Display) {
        warn(self.ctx, &mut self.response, path, error);
    }

    fn mounts(&mut self, path: &Path) -> BTreeSet<PathBuf> {
        let mut mounts = BTreeSet::new();
        if self.ctx.stopping() {
            return mounts;
        }
        match File::open(path) {
            Ok(file) => {
                for line in BufReader::new(file).split(b'\n') {
                    if self.ctx.stopping() {
                        break;
                    }
                    self.ctx.progress();
                    match line {
                        Ok(line) => match mount_path(&line) {
                            Ok(root) => {
                                mounts.insert(root);
                            }
                            Err(error) => self.warn(path, error),
                        },
                        Err(error) => {
                            self.warn(path, error);
                            break;
                        }
                    }
                }
            }
            Err(error) => self.warn(path, error),
        }
        mounts
    }

    fn trash(&mut self, trash: &Path, base: &Path) {
        if self.ctx.stopping() {
            return;
        }
        match self.entries(trash, base) {
            Ok(()) => {}
            Err(error) => self.warn(trash, error),
        }
    }

    fn entries(&mut self, trash: &Path, base: &Path) -> io::Result<()> {
        let Some(metadata) = directory(trash)? else {
            return Ok(());
        };
        if !self.seen.insert((metadata.dev(), metadata.ino())) {
            return Ok(());
        }
        let files = trash.join("files");
        if directory(&files)?.is_none() {
            return Ok(());
        }
        let info = trash.join("info");
        directory(&info)?;
        for entry in fs::read_dir(&files)? {
            if self.ctx.stopping() {
                break;
            }
            self.ctx.progress();
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    self.warn(&files, error);
                    continue;
                }
            };
            let mut name = entry.file_name();
            name.push(".trashinfo");
            let metadata = info.join(name);
            match read_item(entry.path(), &metadata, base, &self.zone) {
                Ok(item) => self.response.items.push(item),
                Err(error) => self.warn(&metadata, error),
            }
        }
        Ok(())
    }
}

fn warn(
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
    path: &Path,
    error: impl fmt::Display,
) {
    ctx.log(Level::Yellow, &format!("Cannot read {path:?}: {error}"));
    response.unreadable.push(Unreadable {
        path: path.into(),
        error: error.to_string(),
    });
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn mount_path(line: &[u8]) -> io::Result<PathBuf> {
    let field = line
        .split(|byte| *byte == b' ')
        .nth(4)
        .ok_or_else(|| invalid("missing mount point"))?;
    let mut path = Vec::new();
    let mut bytes = field.iter().copied();
    while let Some(byte) = bytes.next() {
        path.push(if byte == b'\\' {
            match (bytes.next(), bytes.next(), bytes.next()) {
                (Some(b'0'), Some(b'4'), Some(b'0')) => b' ',
                (Some(b'0'), Some(b'1'), Some(b'1')) => b'\t',
                (Some(b'0'), Some(b'1'), Some(b'2')) => b'\n',
                (Some(b'1'), Some(b'3'), Some(b'4')) => b'\\',
                _ => return Err(invalid("invalid mount point escape")),
            }
        } else {
            byte
        });
    }
    let path = PathBuf::from(OsString::from_vec(path));
    if !path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(invalid("invalid mount point"));
    }
    Ok(path)
}

fn read_item(
    trashed_path: PathBuf,
    info: &Path,
    base: &Path,
    zone: &TimeZone,
) -> io::Result<TrashItem> {
    // Do not follow links or block on a pipe in place of a metadata file.
    let file = File::from(open(
        info,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    if !file.metadata()?.is_file() {
        return Err(invalid("expected a regular trash info file"));
    }
    let mut lines = BufReader::new(file).split(b'\n');
    let header = lines.next().transpose()?.unwrap_or_default();
    if without_cr(&header) != b"[Trash Info]" {
        return Err(invalid("missing [Trash Info] header"));
    }
    let mut original_path = None;
    let mut deleted_ms = None;
    for line in lines {
        let bytes = line?;
        let line = without_cr(&bytes);
        if original_path.is_none()
            && let Some(path) = line.strip_prefix(b"Path=")
        {
            original_path = Some(original_location(path, base)?);
        }
        if deleted_ms.is_none()
            && let Some(date) = line.strip_prefix(b"DeletionDate=")
        {
            deleted_ms = Some(deletion_time(date, zone)?);
        }
        if original_path.is_some() && deleted_ms.is_some() {
            break;
        }
    }
    let original_path = original_path.ok_or_else(|| invalid("missing Path"))?;
    let deleted_ms = deleted_ms.ok_or_else(|| invalid("missing DeletionDate"))?;
    Ok(TrashItem {
        trashed_path,
        original_path,
        deleted_ms,
    })
}

fn without_cr(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\r").unwrap_or(line)
}

fn original_location(encoded: &[u8], base: &Path) -> io::Result<PathBuf> {
    let mut bytes = encoded.iter().copied();
    let mut decoded = Vec::new();
    while let Some(byte) = bytes.next() {
        let byte = if byte == b'%' {
            let mut hex = || {
                bytes
                    .next()
                    .and_then(|digit| char::from(digit).to_digit(16))
                    .ok_or_else(|| invalid("invalid Path escape"))
            };
            (hex()? * 16 + hex()?) as u8
        } else {
            byte
        };
        decoded.push(byte);
    }
    if decoded.is_empty() || decoded.contains(&0) {
        return Err(invalid("invalid Path"));
    }
    let path = PathBuf::from(OsString::from_vec(decoded));
    if !path.is_absolute() && path.components().any(|part| part == Component::ParentDir) {
        return Err(invalid("relative Path contains .."));
    }
    Ok(base.join(path))
}

fn deletion_time(bytes: &[u8], zone: &TimeZone) -> io::Result<i64> {
    if bytes.len() != 19
        || !bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            10 => *byte == b'T',
            13 | 16 => *byte == b':',
            _ => byte.is_ascii_digit(),
        })
    {
        return Err(invalid(
            "expected DeletionDate in YYYY-MM-DDThh:mm:ss format",
        ));
    }
    let date: DateTime = std::str::from_utf8(bytes)
        .map_err(io::Error::other)?
        .parse()
        .map_err(io::Error::other)?;
    let timestamp = zone.to_timestamp(date).map_err(io::Error::other)?;
    Ok(timestamp.as_millisecond())
}

fn clean_temps(ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    let folder = ctx.data_dir().to_path_buf();
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) => {
            warn(ctx, response, &folder, error);
            return;
        }
    };
    let now = SystemTime::now();
    for entry in entries {
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warn(ctx, response, &folder, error);
                continue;
            }
        };
        let name = entry.file_name();
        let name = name.as_encoded_bytes();
        if !name.strip_prefix(b".").is_some_and(|name| {
            name.windows(5)
                .enumerate()
                .any(|(index, part)| index > 0 && index + 5 < name.len() && part == b".tmp-")
        }) {
            continue;
        }
        let path = entry.path();
        let remove = || -> io::Result<bool> {
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.is_file()
                && now
                    .duration_since(metadata.modified()?)
                    .is_ok_and(|age| age > Duration::from_secs(3_600))
            {
                fs::remove_file(&path)?;
                return Ok(true);
            }
            Ok(false)
        };
        match remove() {
            Ok(true) => ctx.log(Level::Info, &format!("Removed old temp file {path:?}")),
            Ok(false) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => warn(ctx, response, &path, error),
        }
    }
}
