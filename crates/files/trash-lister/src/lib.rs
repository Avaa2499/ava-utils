//! Lists what is in the trash and when each item was deleted.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! It reads trash folders laid out as the freedesktop.org trash spec says (as KDE uses):
//! each trash folder has `files/` (the trashed items) and `info/` (one `.trashinfo` file
//! per item, with its original path and deletion date). It only reads; nothing is
//! restored, moved or removed.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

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

/// A trash folder to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashFolder {
    /// The folder holding `files/` and `info/`.
    pub path: PathBuf,
    /// The drive's top folder for a per-drive trash; relative original paths are joined
    /// to it. `None` for the home trash.
    pub top: Option<PathBuf>,
}

/// The trash folders that exist for a request: the home trash, then per drive
/// `.Trash/<uid>` (only if `.Trash` passes the spec's safety checks) and `.Trash-<uid>`.
/// Folders that do not exist are skipped quietly; the same folder is never given twice.
pub fn trash_folders(request: &Request) -> (Vec<TrashFolder>, Vec<Problem>) {
    let mut folders = Vec::new();
    let mut problems = Vec::new();
    if let Some(home) = &request.home_trash
        && is_real_dir(home)
    {
        folders.push(TrashFolder {
            path: home.clone(),
            top: None,
        });
    }
    for root in &request.drive_roots {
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
                        let own = shared.join(request.uid.to_string());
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
        let own = root.join(format!(".Trash-{}", request.uid));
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

/// Lists everything in every trash folder the request points to. Only reads.
pub fn list_trash(request: &Request) -> Listing {
    let (folders, mut problems) = trash_folders(request);
    let mut items = Vec::new();
    for folder in &folders {
        list_folder(folder, &mut items, &mut problems);
    }
    // Oldest deletion first, undated last; ties by path so the order is stable.
    items.sort_by(|a, b| match (a.deleted_at, b.deleted_at) {
        (Some(x), Some(y)) => x.cmp(&y).then_with(|| a.path.cmp(&b.path)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.path.cmp(&b.path),
    });
    Listing { items, problems }
}

/// Info files bigger than this are not read; real ones are a few hundred bytes.
const MAX_INFO_BYTES: u64 = 64 * 1024;

/// Lists one trash folder into `items`, noting anything odd in `problems`.
pub fn list_folder(folder: &TrashFolder, items: &mut Vec<TrashItem>, problems: &mut Vec<Problem>) {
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
pub struct TrashInfo {
    /// The original path, decoded, exactly as written (absolute or relative).
    pub path: PathBuf,
    /// The deletion date, if the file has one.
    pub deleted_at: Option<DeletionDate>,
}

/// Reads the text of a `.trashinfo` file. A missing `Path` key, or a `DeletionDate` that
/// is not `YYYY-MM-DDThh:mm:ss`, is an error, given as a short reason.
pub fn parse_trash_info(text: &str) -> Result<TrashInfo, String> {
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
            date = Some(parse_date(value)?);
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
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn request(home: Option<PathBuf>, roots: Vec<PathBuf>) -> Request {
        Request {
            home_trash: home,
            drive_roots: roots,
            uid: 1000,
        }
    }

    #[test]
    fn finds_home_and_per_drive_trash_folders() {
        let dir = TempDir::new();
        let home = dir.mkdir("home/.local/share/Trash");
        let drive = dir.mkdir("drive");
        let shared = dir.mkdir("drive/.Trash");
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o1777)).expect("chmod");
        let shared_own = dir.mkdir("drive/.Trash/1000");
        dir.mkdir("drive/.Trash/1001");
        let own = dir.mkdir("drive/.Trash-1000");
        let empty_drive = dir.mkdir("empty-drive");

        let (folders, problems) = trash_folders(&request(
            Some(home.clone()),
            vec![drive.clone(), empty_drive],
        ));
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
    fn a_shared_trash_without_the_sticky_bit_is_refused() {
        let dir = TempDir::new();
        let drive = dir.mkdir("drive");
        let shared = dir.mkdir("drive/.Trash");
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).expect("chmod");
        dir.mkdir("drive/.Trash/1000");
        let (folders, problems) = trash_folders(&request(None, vec![drive]));
        assert!(folders.is_empty());
        assert_eq!(problems.len(), 1);
        assert!(matches!(
            problems[0].kind,
            ProblemKind::UnsafeTrashFolder(_)
        ));
    }

    #[test]
    fn a_shared_trash_that_is_a_link_is_refused() {
        let dir = TempDir::new();
        let drive = dir.mkdir("drive");
        let elsewhere = dir.mkdir("elsewhere");
        fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o1777)).expect("chmod");
        dir.mkdir("elsewhere/1000");
        std::os::unix::fs::symlink(&elsewhere, drive.join(".Trash")).expect("link");
        let (folders, problems) = trash_folders(&request(None, vec![drive]));
        assert!(folders.is_empty());
        assert!(matches!(
            problems[0].kind,
            ProblemKind::UnsafeTrashFolder(_)
        ));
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

    #[test]
    fn lists_items_oldest_first_with_origin_and_date() {
        let dir = TempDir::new();
        let home = dir.mkdir("home-trash");
        let drive = dir.mkdir("drive");
        let drive_trash = drive.join(".Trash-1000");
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

        let listing = list_trash(&request(Some(home.clone()), vec![drive.clone()]));
        assert_eq!(listing.problems, vec![]);
        let items = &listing.items;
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

        let listing = list_trash(&request(Some(home.clone()), vec![]));
        let names: Vec<_> = listing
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
        assert_eq!(listing.items[1].original_path, None);

        let mut kinds: Vec<_> = listing
            .problems
            .iter()
            .map(|p| (p.path.file_name().map(|n| n.to_owned()), p.kind.clone()))
            .collect();
        kinds.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(kinds.len(), 3);
        assert!(matches!(kinds[0].1, ProblemKind::BadInfo(_)));
        assert_eq!(kinds[1].1, ProblemKind::InfoWithoutItem);
        assert_eq!(kinds[2].1, ProblemKind::MissingInfo);
    }

    #[test]
    fn nothing_to_list_is_an_empty_listing() {
        let dir = TempDir::new();
        let listing = list_trash(&request(Some(dir.0.join("no-trash")), vec![dir.0.clone()]));
        assert_eq!(listing, Listing::default());
    }

    #[test]
    fn the_same_folder_is_given_once() {
        let dir = TempDir::new();
        let drive = dir.mkdir("drive");
        let own = dir.mkdir("drive/.Trash-1000");
        let (folders, _) = trash_folders(&request(Some(own), vec![drive.clone(), drive]));
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].top, None);
    }

    fn date(y: i32, mo: u8, d: u8, h: u8, mi: u8, s: u8) -> DeletionDate {
        DeletionDate {
            year: y,
            month: mo,
            day: d,
            hour: h,
            minute: mi,
            second: s,
        }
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
        use std::os::unix::ffi::OsStrExt;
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
            parse_date("2024-03-05T14:07:09.123+01:00"),
            Ok(date(2024, 3, 5, 14, 7, 9))
        );
        assert!(date(2023, 12, 31, 23, 59, 59) < date(2024, 1, 1, 0, 0, 0));
        assert!(date(2024, 1, 2, 0, 0, 0) > date(2024, 1, 1, 23, 0, 0));
    }
}
