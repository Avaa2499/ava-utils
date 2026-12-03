//! Lists what is in the trash and when each item was deleted.
//!
//! It reads trash folders laid out as the freedesktop.org trash spec says (as KDE uses):
//! each trash folder has `files/` (the trashed items) and `info/` (one `.trashinfo` file
//! per item, with its original path and deletion date). It looks in the home trash and in
//! the trash folders of every drive. It only reads; nothing is restored, moved or removed.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use au_core::{Ctx, Level};

/// What to do. The trash folders to read come from the settings `home_trash` and `drives`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// List everything in the trash.
    List,
}

/// Everything found in the trash.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Response {
    /// The trashed items, oldest deletion first; items without a date come last.
    pub items: Vec<TrashItem>,
    /// Things that looked wrong. The listing goes on past each of them.
    pub problems: Vec<Problem>,
}

/// Why nothing could be listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A setting has a value that can't be used.
    BadSetting {
        name: String,
        value: String,
        reason: String,
    },
    /// `home_trash` is `auto`, but neither `XDG_DATA_HOME` nor `HOME` is set.
    NoHome,
    /// `drives` is `auto`, but the list of mounted drives could not be read.
    Mounts(String),
    /// The user id, which names the per-drive trash folders, could not be found.
    Uid(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadSetting {
                name,
                value,
                reason,
            } => write!(f, "setting {name} = {value:?}: {reason}"),
            Error::NoHome => write!(f, "neither XDG_DATA_HOME nor HOME is set"),
            Error::Mounts(e) => write!(f, "could not read the mounted drives: {e}"),
            Error::Uid(e) => write!(f, "could not find the user id: {e}"),
        }
    }
}

impl std::error::Error for Error {}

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
    /// When it was deleted, as Unix seconds (UTC). The trash stores local time; it is
    /// converted with the system's time zone. `None` if its info file is missing or broken.
    pub deleted_at: Option<i64>,
    /// True if the item is a folder.
    pub is_dir: bool,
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

/// The one door. Only reads.
pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    match request {
        Request::List => list(ctx),
    }
}

/// Lists everything in every trash folder.
fn list(ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let home_trash = home_trash(ctx)?;
    let drives = drives(ctx)?;
    let uid = current_uid()?;
    let (folders, mut problems) = trash_folders(home_trash.as_deref(), &drives, uid);
    let mut items = Vec::new();
    for folder in &folders {
        ctx.progress();
        list_folder(folder, &mut items, &mut problems, ctx);
    }
    // Oldest deletion first, undated last; ties by path so the order is stable.
    items.sort_by(|a, b| match (a.deleted_at, b.deleted_at) {
        (Some(x), Some(y)) => x.cmp(&y).then_with(|| a.path.cmp(&b.path)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.path.cmp(&b.path),
    });
    for problem in &problems {
        if let ProblemKind::UnsafeTrashFolder(reason) = &problem.kind {
            let message = format!("not reading {}: {reason}", problem.path.display());
            ctx.log(Level::Yellow, &message);
        }
    }
    let message = format!(
        "listed {} items in {} trash folders, {} problems",
        items.len(),
        folders.len(),
        problems.len()
    );
    ctx.log(Level::Info, &message);
    Ok(Response { items, problems })
}

/// The user id this process runs as: the owner of `/proc/self`.
fn current_uid() -> Result<u32, Error> {
    fs::metadata("/proc/self")
        .map(|m| m.uid())
        .map_err(|e| Error::Uid(e.to_string()))
}

/// A setting's value, or its manifest default.
fn setting(ctx: &dyn Ctx<Response>, name: &str, default: &str) -> String {
    ctx.setting(name).unwrap_or_else(|| default.to_string())
}

/// `part` of setting `name` as an absolute path, or a `BadSetting` error.
fn absolute(name: &str, value: &str, part: &str) -> Result<PathBuf, Error> {
    let path = PathBuf::from(part);
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(Error::BadSetting {
            name: name.to_string(),
            value: value.to_string(),
            reason: format!("{part:?} is not an absolute path"),
        })
    }
}

/// The home trash folder: `auto` is `$XDG_DATA_HOME/Trash`, else
/// `$HOME/.local/share/Trash`; empty means none.
fn home_trash(ctx: &dyn Ctx<Response>) -> Result<Option<PathBuf>, Error> {
    let value = setting(ctx, "home_trash", "auto");
    match value.as_str() {
        "" => Ok(None),
        "auto" => {
            let data_home = std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| {
                    std::env::var_os("HOME")
                        .map(PathBuf::from)
                        .filter(|p| p.is_absolute())
                        .map(|home| home.join(".local/share"))
                })
                .ok_or(Error::NoHome)?;
            Ok(Some(data_home.join("Trash")))
        }
        _ => absolute("home_trash", &value, &value).map(Some),
    }
}

/// The top folders of the drives to check: `auto` is every mounted drive, otherwise a
/// `:`-separated list; empty means none.
fn drives(ctx: &dyn Ctx<Response>) -> Result<Vec<PathBuf>, Error> {
    let value = setting(ctx, "drives", "auto");
    match value.as_str() {
        "" => Ok(Vec::new()),
        "auto" => fs::read_to_string("/proc/self/mounts")
            .map(|text| mount_points(&text))
            .map_err(|e| Error::Mounts(e.to_string())),
        _ => value
            .split(':')
            .filter(|part| !part.is_empty())
            .map(|part| absolute("drives", &value, part))
            .collect(),
    }
}

/// Kernel file systems that never hold a trash folder.
const PSEUDO_FS: &[&str] = &[
    "proc",
    "sysfs",
    "devtmpfs",
    "devpts",
    "cgroup",
    "cgroup2",
    "securityfs",
    "pstore",
    "bpf",
    "debugfs",
    "tracefs",
    "configfs",
    "fusectl",
    "mqueue",
    "hugetlbfs",
    "autofs",
    "binfmt_misc",
    "efivarfs",
    "nsfs",
    "rpc_pipefs",
];

/// The mount points in `/proc/self/mounts` text, skipping kernel file systems. Bytes the
/// kernel writes as `\ooo` (such as spaces) are decoded.
fn mount_points(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split(' ');
            let point = fields.nth(1)?;
            let fs_type = fields.next()?;
            if PSEUDO_FS.contains(&fs_type) {
                return None;
            }
            Some(PathBuf::from(OsString::from_vec(octal_decode(point))))
        })
        .collect()
}

/// Undoes the `\ooo` escapes the kernel writes in mount points.
fn octal_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let code = bytes.get(i + 1..i + 4).filter(|d| {
            bytes[i] == b'\\' && d[0] <= b'3' && d.iter().all(|c| (b'0'..=b'7').contains(c))
        });
        match code {
            Some(d) => {
                out.push(d.iter().fold(0, |n, c| n * 8 + (c - b'0')));
                i += 4;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    out
}

/// A trash folder to read.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TrashFolder {
    /// The folder holding `files/` and `info/`.
    path: PathBuf,
    /// The drive's top folder for a per-drive trash; relative original paths are joined
    /// to it. `None` for the home trash.
    top: Option<PathBuf>,
}

/// The trash folders that exist: the home trash, then per drive `.Trash/<uid>` (only if
/// `.Trash` passes the spec's safety checks) and `.Trash-<uid>`. Folders that do not exist
/// are skipped quietly; the same folder is never given twice.
fn trash_folders(
    home_trash: Option<&Path>,
    drive_roots: &[PathBuf],
    uid: u32,
) -> (Vec<TrashFolder>, Vec<Problem>) {
    let mut folders = Vec::new();
    let mut problems = Vec::new();
    if let Some(home) = home_trash
        && is_real_dir(home)
    {
        folders.push(TrashFolder {
            path: home.to_path_buf(),
            top: None,
        });
    }
    for root in drive_roots {
        let shared = root.join(".Trash");
        match fs::symlink_metadata(&shared) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => problems.push(Problem {
                path: shared,
                kind: ProblemKind::Unreadable(e.to_string()),
            }),
            Ok(meta) => {
                let kind = meta.file_type();
                let reason = if kind.is_symlink() {
                    Some("it is a symbolic link")
                } else if !kind.is_dir() {
                    Some("it is not a folder")
                } else if meta.permissions().mode() & 0o1000 == 0 {
                    Some("its sticky bit is not set")
                } else {
                    None
                };
                match reason {
                    Some(reason) => problems.push(Problem {
                        path: shared,
                        kind: ProblemKind::UnsafeTrashFolder(reason.to_string()),
                    }),
                    None => {
                        let own = shared.join(uid.to_string());
                        if is_real_dir(&own) {
                            folders.push(TrashFolder {
                                path: own,
                                top: Some(root.clone()),
                            });
                        }
                    }
                }
            }
        }
        let own = root.join(format!(".Trash-{uid}"));
        if is_real_dir(&own) {
            folders.push(TrashFolder {
                path: own,
                top: Some(root.clone()),
            });
        }
    }
    // The same folder can be reached twice, e.g. when the home trash is on a listed drive
    // root or a drive root is given twice.
    let mut seen = HashSet::new();
    folders.retain(|f| seen.insert(fs::canonicalize(&f.path).unwrap_or_else(|_| f.path.clone())));
    (folders, problems)
}

/// Info files bigger than this are not read; real ones are a few hundred bytes.
const MAX_INFO_BYTES: u64 = 64 * 1024;

/// Lists one trash folder into `items`, noting anything odd in `problems`.
fn list_folder(
    folder: &TrashFolder,
    items: &mut Vec<TrashItem>,
    problems: &mut Vec<Problem>,
    ctx: &mut dyn Ctx<Response>,
) {
    let files_dir = folder.path.join("files");
    let info_dir = folder.path.join("info");
    let mut names = HashSet::new();
    match fs::read_dir(&files_dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => problems.push(Problem {
            path: files_dir.clone(),
            kind: ProblemKind::Unreadable(e.to_string()),
        }),
        Ok(entries) => {
            for entry in entries {
                ctx.progress();
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(e) => {
                        problems.push(Problem {
                            path: files_dir.clone(),
                            kind: ProblemKind::Unreadable(e.to_string()),
                        });
                        continue;
                    }
                };
                let name = entry.file_name();
                let path = entry.path();
                let is_dir = fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_dir());
                let mut info_name = name.clone();
                info_name.push(".trashinfo");
                let info_path = info_dir.join(&info_name);
                let (original_path, deleted_at) = match read_info(&info_path) {
                    Ok(info) => {
                        let original = match &folder.top {
                            Some(top) if info.path.is_relative() => top.join(&info.path),
                            _ => info.path,
                        };
                        (Some(original), info.deleted_at)
                    }
                    Err(kind) => {
                        problems.push(Problem {
                            path: info_path,
                            kind,
                        });
                        (None, None)
                    }
                };
                names.insert(name);
                items.push(TrashItem {
                    trash: folder.path.clone(),
                    path,
                    original_path,
                    deleted_at,
                    is_dir,
                });
            }
        }
    }
    // Info files whose item is gone are reported, not listed.
    if let Ok(entries) = fs::read_dir(&info_dir) {
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let bytes = file_name.as_bytes();
            if let Some(stem) = bytes.strip_suffix(b".trashinfo")
                && !names.contains(OsStr::from_bytes(stem))
            {
                problems.push(Problem {
                    path: entry.path(),
                    kind: ProblemKind::InfoWithoutItem,
                });
            }
        }
    }
}

/// Reads and parses one info file.
fn read_info(path: &Path) -> Result<TrashInfo, ProblemKind> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(ProblemKind::MissingInfo),
        Err(e) => return Err(ProblemKind::Unreadable(e.to_string())),
    };
    let mut bytes = Vec::new();
    file.take(MAX_INFO_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| ProblemKind::Unreadable(e.to_string()))?;
    if bytes.len() as u64 > MAX_INFO_BYTES {
        return Err(ProblemKind::BadInfo("info file is too big".to_string()));
    }
    parse_trash_info(&String::from_utf8_lossy(&bytes)).map_err(ProblemKind::BadInfo)
}

/// True if `path` is a folder and not a symbolic link.
fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_dir())
}

/// What one `.trashinfo` file says.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TrashInfo {
    /// The original path, decoded, exactly as written (absolute or relative).
    path: PathBuf,
    /// The deletion date as Unix seconds, if the file has one.
    deleted_at: Option<i64>,
}

/// Reads the text of a `.trashinfo` file. A missing `Path` key, or a `DeletionDate` that
/// is not `YYYY-MM-DDThh:mm:ss`, is an error, given as a short reason.
fn parse_trash_info(text: &str) -> Result<TrashInfo, String> {
    let mut in_group = false;
    let mut path = None;
    let mut date = None;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.starts_with('[') {
            in_group = line == "[Trash Info]";
            continue;
        }
        if !in_group {
            continue;
        }
        // The first value of a key wins.
        if let Some(value) = line.strip_prefix("Path=") {
            if path.is_none() {
                path = Some(PathBuf::from(OsString::from_vec(percent_decode(value)?)));
            }
        } else if let Some(value) = line.strip_prefix("DeletionDate=")
            && date.is_none()
        {
            let bad = || format!("bad DeletionDate: {value}");
            date = Some(local_to_unix(parse_date(value)?).ok_or_else(bad)?);
        }
    }
    let path = path.ok_or("no Path key in a [Trash Info] group")?;
    Ok(TrashInfo {
        path,
        deleted_at: date,
    })
}

/// Undoes `%XX` escapes, giving the raw bytes of the path.
fn percent_decode(text: &str) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let byte = bytes
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or_else(|| format!("bad % escape in path: {text}"))?;
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Ok(out)
}

/// A deletion date as the trash stores it: local time, with no time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DeletionDate {
    year: i32,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
}

/// Local time to Unix seconds, using the system's time zone (and its daylight saving
/// rules for that date). `None` if the system can't represent it.
fn local_to_unix(d: DeletionDate) -> Option<i64> {
    // SAFETY: `tm` is plain data; all-zero is a valid value (a null `tm_zone` is allowed).
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = d.year - 1900;
    tm.tm_mon = i32::from(d.month) - 1;
    tm.tm_mday = i32::from(d.day);
    tm.tm_hour = i32::from(d.hour);
    tm.tm_min = i32::from(d.minute);
    tm.tm_sec = i32::from(d.second);
    tm.tm_isdst = -1;
    // SAFETY: `tm` is a valid, exclusively borrowed `tm`; mktime only reads and normalises it.
    let t = unsafe { libc::mktime(&mut tm) };
    (t != -1).then_some(t)
}

/// Parses `YYYY-MM-DDThh:mm:ss`. Anything after the seconds (some tools add a fraction
/// or a time zone) is ignored.
fn parse_date(text: &str) -> Result<DeletionDate, String> {
    let bad = || format!("bad DeletionDate: {text}");
    let b = text.as_bytes();
    if b.len() < 19
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return Err(bad());
    }
    let num = |from: usize, to: usize| -> Result<u32, String> {
        let part = &b[from..to];
        if !part.iter().all(u8::is_ascii_digit) {
            return Err(bad());
        }
        Ok(part.iter().fold(0, |n, d| n * 10 + u32::from(d - b'0')))
    };
    let date = DeletionDate {
        year: num(0, 4)? as i32,
        month: num(5, 7)? as u8,
        day: num(8, 10)? as u8,
        hour: num(11, 13)? as u8,
        minute: num(14, 16)? as u8,
        second: num(17, 19)? as u8,
    };
    let valid = (1..=12).contains(&date.month)
        && (1..=31).contains(&date.day)
        && date.hour < 24
        && date.minute < 60
        && date.second < 61;
    if valid { Ok(date) } else { Err(bad()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use au_core::{LogLine, TestCtx};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A temporary folder that is removed when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> TempDir {
            static COUNT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "trash-lister-test-{}-{}",
                std::process::id(),
                COUNT.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }
        fn mkdir(&self, rel: &str) -> PathBuf {
            let path = self.0.join(rel);
            fs::create_dir_all(&path).expect("mkdir");
            path
        }
        /// A test context whose data folder is inside this temp folder, reading only
        /// the given home trash and drives.
        fn ctx(&self, home: Option<&Path>, drives: &[&Path]) -> TestCtx<Response> {
            let drives: Vec<_> = drives.iter().map(|d| d.to_str().expect("utf8")).collect();
            TestCtx::new(self.0.join("data"))
                .with_setting("home_trash", home.map_or("", |h| h.to_str().expect("utf8")))
                .with_setting("drives", &drives.join(":"))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn uid() -> u32 {
        current_uid().expect("uid")
    }

    /// Puts an item in a trash folder, with an info file if `info` is given.
    fn trash_item(trash: &Path, name: &str, info: Option<&str>) {
        fs::create_dir_all(trash.join("files")).expect("mkdir");
        fs::create_dir_all(trash.join("info")).expect("mkdir");
        fs::write(trash.join("files").join(name), b"x").expect("write");
        if let Some(info) = info {
            let info_path = trash.join("info").join(format!("{name}.trashinfo"));
            fs::write(info_path, info).expect("write");
        }
    }

    fn date(y: i32, mo: u8, d: u8, h: u8, mi: u8, s: u8) -> i64 {
        local_to_unix(DeletionDate {
            year: y,
            month: mo,
            day: d,
            hour: h,
            minute: mi,
            second: s,
        })
        .expect("representable")
    }

    #[test]
    fn local_times_become_unix_seconds_in_the_system_zone() {
        let t = date(2024, 3, 5, 14, 7, 9);
        // SAFETY: plain data, filled by localtime_r.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let time = t as libc::time_t;
        // SAFETY: both pointers are valid for the call.
        assert!(!unsafe { libc::localtime_r(&time, &mut tm) }.is_null());
        let back = (
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec,
        );
        assert_eq!(back, (2024, 3, 5, 14, 7, 9));
        assert!(date(2023, 1, 1, 9, 30, 0) < date(2024, 5, 1, 10, 0, 0));
        assert_eq!(
            date(2024, 1, 2, 0, 0, 0) - date(2024, 1, 1, 0, 0, 0),
            86_400
        );
    }

    #[test]
    fn finds_home_and_per_drive_trash_folders() {
        let dir = TempDir::new();
        let uid = uid();
        let home = dir.mkdir("home/.local/share/Trash");
        let drive = dir.mkdir("drive");
        let shared = dir.mkdir("drive/.Trash");
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o1777)).expect("chmod");
        let shared_own = dir.mkdir(&format!("drive/.Trash/{uid}"));
        dir.mkdir(&format!("drive/.Trash/{}", uid + 1));
        let own = dir.mkdir(&format!("drive/.Trash-{uid}"));
        let empty_drive = dir.mkdir("empty-drive");

        let (folders, problems) = trash_folders(Some(&home), &[drive.clone(), empty_drive], uid);
        assert_eq!(problems, vec![]);
        let top = Some(drive);
        assert_eq!(
            folders,
            vec![
                TrashFolder {
                    path: home,
                    top: None
                },
                TrashFolder {
                    path: shared_own,
                    top: top.clone()
                },
                TrashFolder { path: own, top },
            ]
        );
    }

    #[test]
    fn a_shared_trash_without_the_sticky_bit_is_refused_and_logged() {
        let dir = TempDir::new();
        let drive = dir.mkdir("drive");
        let shared = dir.mkdir("drive/.Trash");
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).expect("chmod");
        trash_item(&shared.join(uid().to_string()), "a.txt", None);
        let mut ctx = dir.ctx(None, &[&drive]);
        let response = run(Request::List, &mut ctx).expect("lists");
        assert!(response.items.is_empty());
        assert_eq!(response.problems.len(), 1);
        assert!(matches!(
            response.problems[0].kind,
            ProblemKind::UnsafeTrashFolder(_)
        ));
        assert_eq!(ctx.logs[0].level, Level::Yellow);
        assert!(ctx.logs[0].message.contains("sticky bit"));
    }

    #[test]
    fn a_shared_trash_that_is_a_link_is_refused() {
        let dir = TempDir::new();
        let drive = dir.mkdir("drive");
        let elsewhere = dir.mkdir("elsewhere");
        fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o1777)).expect("chmod");
        dir.mkdir(&format!("elsewhere/{}", uid()));
        std::os::unix::fs::symlink(&elsewhere, drive.join(".Trash")).expect("link");
        let (folders, problems) = trash_folders(None, &[drive], uid());
        assert!(folders.is_empty());
        assert!(matches!(
            problems[0].kind,
            ProblemKind::UnsafeTrashFolder(_)
        ));
    }

    #[test]
    fn lists_items_oldest_first_with_origin_and_date() {
        let dir = TempDir::new();
        let home = dir.mkdir("home-trash");
        let drive = dir.mkdir("drive");
        let drive_trash = drive.join(format!(".Trash-{}", uid()));
        trash_item(
            &home,
            "new.txt",
            Some("[Trash Info]\nPath=/home/me/new.txt\nDeletionDate=2024-05-01T10:00:00\n"),
        );
        trash_item(
            &drive_trash,
            "old.txt",
            Some("[Trash Info]\nPath=docs/old.txt\nDeletionDate=2023-01-01T09:30:00\n"),
        );
        fs::create_dir_all(home.join("files/a-folder")).expect("mkdir");
        fs::write(
            home.join("info/a-folder.trashinfo"),
            "[Trash Info]\nPath=/home/me/a-folder\nDeletionDate=2024-06-01T00:00:00\n",
        )
        .expect("write");

        let mut ctx = dir.ctx(Some(&home), &[&drive]);
        let response = run(Request::List, &mut ctx).expect("lists");
        assert_eq!(response.problems, vec![]);
        let items = &response.items;
        assert_eq!(items.len(), 3);

        assert_eq!(items[0].trash, drive_trash);
        assert_eq!(items[0].path, drive_trash.join("files/old.txt"));
        assert_eq!(items[0].original_path, Some(drive.join("docs/old.txt")));
        assert_eq!(items[0].deleted_at, Some(date(2023, 1, 1, 9, 30, 0)));
        assert!(!items[0].is_dir);

        assert_eq!(
            items[1].original_path,
            Some(PathBuf::from("/home/me/new.txt"))
        );
        assert_eq!(items[2].path, home.join("files/a-folder"));
        assert!(items[2].is_dir);

        // One per trash folder and one per item.
        assert_eq!(ctx.progress_calls, 2 + 3);
        assert_eq!(
            ctx.logs,
            vec![LogLine {
                level: Level::Info,
                message: "listed 3 items in 2 trash folders, 0 problems".into()
            }]
        );
        assert!(ctx.emitted.is_empty());
    }

    #[test]
    fn odd_entries_are_reported_and_listing_goes_on() {
        let dir = TempDir::new();
        let home = dir.mkdir("home-trash");
        trash_item(&home, "no-info.txt", None);
        trash_item(&home, "bad-info.txt", Some("garbage"));
        trash_item(
            &home,
            "fine.txt",
            Some("[Trash Info]\nPath=/x/fine.txt\nDeletionDate=2024-01-01T00:00:00\n"),
        );
        fs::write(
            home.join("info/gone.txt.trashinfo"),
            "[Trash Info]\nPath=/x/gone.txt\n",
        )
        .expect("write");

        let mut ctx = dir.ctx(Some(&home), &[]);
        let response = run(Request::List, &mut ctx).expect("lists");
        let names: Vec<_> = response
            .items
            .iter()
            .map(|i| i.path.file_name().map(|n| n.to_owned()))
            .collect();
        // Dated first, then undated by path.
        assert_eq!(
            names,
            vec![
                Some("fine.txt".into()),
                Some("bad-info.txt".into()),
                Some("no-info.txt".into())
            ]
        );
        assert_eq!(response.items[1].original_path, None);

        let mut kinds: Vec<_> = response
            .problems
            .iter()
            .map(|p| (p.path.file_name().map(|n| n.to_owned()), p.kind.clone()))
            .collect();
        kinds.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(kinds.len(), 3);
        assert!(matches!(kinds[0].1, ProblemKind::BadInfo(_)));
        assert_eq!(kinds[1].1, ProblemKind::InfoWithoutItem);
        assert_eq!(kinds[2].1, ProblemKind::MissingInfo);
        assert_eq!(
            ctx.logs.last().map(|l| l.message.as_str()),
            Some("listed 3 items in 1 trash folders, 3 problems")
        );
    }

    #[test]
    fn nothing_to_list_is_an_empty_response() {
        let dir = TempDir::new();
        let no_trash = dir.0.join("no-trash");
        let mut ctx = dir.ctx(Some(&no_trash), &[&dir.0]);
        let response = run(Request::List, &mut ctx).expect("lists");
        assert_eq!(response, Response::default());
        assert_eq!(ctx.progress_calls, 0);
    }

    #[test]
    fn empty_settings_mean_no_trash_folders() {
        let dir = TempDir::new();
        let mut ctx = dir.ctx(None, &[]);
        let response = run(Request::List, &mut ctx).expect("lists");
        assert_eq!(response, Response::default());
    }

    #[test]
    fn the_same_folder_is_given_once() {
        let dir = TempDir::new();
        let drive = dir.mkdir("drive");
        let own = dir.mkdir(&format!("drive/.Trash-{}", uid()));
        let (folders, _) = trash_folders(Some(&own), &[drive.clone(), drive], uid());
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].top, None);
    }

    #[test]
    fn relative_paths_in_settings_are_errors() {
        let dir = TempDir::new();
        let mut ctx = TestCtx::new(dir.0.join("data"))
            .with_setting("home_trash", "")
            .with_setting("drives", "/media/usb:media/other");
        let err = run(Request::List, &mut ctx).expect_err("refused");
        assert_eq!(
            err,
            Error::BadSetting {
                name: "drives".into(),
                value: "/media/usb:media/other".into(),
                reason: "\"media/other\" is not an absolute path".into(),
            }
        );
        assert!(err.to_string().starts_with("setting drives = "));

        let mut ctx = TestCtx::new(dir.0.join("data")).with_setting("home_trash", "Trash");
        assert!(matches!(
            run(Request::List, &mut ctx),
            Err(Error::BadSetting { .. })
        ));
    }

    #[test]
    fn reads_mount_points() {
        let text = "proc /proc proc rw 0 0\n\
                    /dev/sda1 / ext4 rw 0 0\n\
                    /dev/sdb1 /run/media/me/My\\040Drive vfat rw 0 0\n\
                    tmpfs /tmp tmpfs rw 0 0\n\
                    sysfs /sys sysfs rw 0 0\n";
        assert_eq!(
            mount_points(text),
            vec![
                PathBuf::from("/"),
                PathBuf::from("/run/media/me/My Drive"),
                PathBuf::from("/tmp"),
            ]
        );
        assert_eq!(octal_decode("a\\134b\\9"), b"a\\b\\9");
    }

    #[test]
    fn parses_a_trash_info_file() {
        let text = "[Trash Info]\nPath=/home/me/My%20Docs/caf%C3%A9.txt\nDeletionDate=2024-03-05T14:07:09\n";
        let info = parse_trash_info(text).expect("parses");
        assert_eq!(info.path, PathBuf::from("/home/me/My Docs/café.txt"));
        assert_eq!(info.deleted_at, Some(date(2024, 3, 5, 14, 7, 9)));
    }

    #[test]
    fn keeps_relative_paths_and_ignores_other_groups() {
        let text = "[Other]\nPath=/nope\n[Trash Info]\nPath=photos/a.jpg\nPath=/second\n";
        let info = parse_trash_info(text).expect("parses");
        assert_eq!(info.path, PathBuf::from("photos/a.jpg"));
        assert_eq!(info.deleted_at, None);
    }

    #[test]
    fn decodes_bytes_that_are_not_utf8() {
        let info = parse_trash_info("[Trash Info]\nPath=/a%FFb\n").expect("parses");
        assert_eq!(info.path.as_os_str().as_bytes(), b"/a\xffb");
    }

    #[test]
    fn rejects_broken_files() {
        assert!(parse_trash_info("").is_err());
        assert!(parse_trash_info("Path=/x\n").is_err());
        assert!(parse_trash_info("[Trash Info]\nPath=/x%zz\n").is_err());
        assert!(parse_trash_info("[Trash Info]\nPath=/x%2\n").is_err());
        assert!(parse_trash_info("[Trash Info]\nPath=/x\nDeletionDate=yesterday\n").is_err());
        let bad_month = "[Trash Info]\nPath=/x\nDeletionDate=2024-13-01T00:00:00\n";
        assert!(parse_trash_info(bad_month).is_err());
    }

    #[test]
    fn dates_with_extra_bits_and_order() {
        assert_eq!(
            parse_date("2024-03-05T14:07:09.123+01:00").map(local_to_unix),
            Ok(Some(date(2024, 3, 5, 14, 7, 9)))
        );
        assert!(date(2023, 12, 31, 23, 59, 59) < date(2024, 1, 1, 0, 0, 0));
        assert!(date(2024, 1, 2, 0, 0, 0) > date(2024, 1, 1, 23, 0, 0));
    }
}
