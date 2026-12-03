//! Lists the files in a folder that match a set of filters.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! Every filter reads only what the file system says about an entry (name, size, dates,
//! entry type, permissions). No file is ever opened. Symbolic links are never followed,
//! so a link to a folder is listed as a link and never walked into.

use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What to search and how to filter it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    /// The folder to search.
    pub folder: PathBuf,
    /// How many folder levels to go down. `None` means no limit; `Some(0)` means only the
    /// folder's own entries.
    pub max_depth: Option<usize>,
    /// The filters. An entry is listed only if it passes all of them.
    pub filters: Filters,
}

/// Filters on what can be read without opening a file. Every field left at its default
/// lets everything through. All set filters must match (they are combined with AND).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filters {
    /// A name pattern: `*` matches any run of characters, `?` matches one character.
    /// It is matched against the entry's name, not its whole path.
    pub name: Option<NamePattern>,
    /// Only entries at least this many bytes long.
    pub min_size: Option<u64>,
    /// Only entries at most this many bytes long.
    pub max_size: Option<u64>,
    /// Only entries last changed at or after this time.
    pub modified_after: Option<SystemTime>,
    /// Only entries last changed at or before this time.
    pub modified_before: Option<SystemTime>,
    /// Only empty files and empty folders. Folders are listed only when this is set.
    pub empty: bool,
    /// Only symbolic links whose target does not exist.
    pub broken_link: bool,
    /// Only entries with odd permissions (see [`has_odd_permissions`]).
    pub odd_permissions: bool,
    /// Only entries whose name other systems can't take (see [`unportable_reason`]).
    pub unportable_name: bool,
}

/// A name pattern with `*` and `?` wildcards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamePattern {
    /// The pattern text.
    pub pattern: String,
    /// When false, upper and lower case letters count as the same.
    pub case_sensitive: bool,
}

impl NamePattern {
    /// True if `name` matches this pattern.
    pub fn matches(&self, name: &str) -> bool {
        if self.case_sensitive {
            glob_match(
                &self.pattern.chars().collect::<Vec<_>>(),
                &name.chars().collect::<Vec<_>>(),
            )
        } else {
            let p: Vec<char> = self.pattern.chars().flat_map(char::to_lowercase).collect();
            let n: Vec<char> = name.chars().flat_map(char::to_lowercase).collect();
            glob_match(&p, &n)
        }
    }
}

/// What the search found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// The paths that passed every filter, sorted.
    pub paths: Vec<PathBuf>,
    /// Places under the folder that could not be read, so the list may be missing entries
    /// from them. The search goes on past them.
    pub unreadable: Vec<Unreadable>,
}

/// A place the search could not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable {
    pub path: PathBuf,
    pub error: String,
}

/// Why a search could not run at all.
#[derive(Debug)]
pub enum FindError {
    /// The folder could not be read.
    Folder { path: PathBuf, error: io::Error },
    /// The given path is not a folder.
    NotAFolder(PathBuf),
}

impl std::fmt::Display for FindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FindError::Folder { path, error } => {
                write!(f, "cannot read folder {}: {error}", path.display())
            }
            FindError::NotAFolder(path) => write!(f, "not a folder: {}", path.display()),
        }
    }
}

impl std::error::Error for FindError {}

/// Lists the entries under `search.folder` that pass every filter.
pub fn find(search: &Search) -> Result<Found, FindError> {
    let root_meta = fs::metadata(&search.folder).map_err(|error| FindError::Folder {
        path: search.folder.clone(),
        error,
    })?;
    if !root_meta.is_dir() {
        return Err(FindError::NotAFolder(search.folder.clone()));
    }
    // Read the top folder up front so an unreadable start is an error, not an empty list.
    let top = fs::read_dir(&search.folder).map_err(|error| FindError::Folder {
        path: search.folder.clone(),
        error,
    })?;

    let mut found = Found::default();
    // Folders still to read, with their depth below the start folder. Only paths are kept,
    // so a wide tree never holds many folders open at once.
    let mut pending: Vec<(PathBuf, usize)> = Vec::new();
    let mut current = Some((top, 0, search.folder.clone()));

    while let Some((entries, depth, dir)) = current.take() {
        for entry in entries {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    found.unreadable.push(Unreadable {
                        path: dir.clone(),
                        error: e.to_string(),
                    });
                    continue;
                }
            };
            let path = entry.path();
            // Never follows links: this describes the entry itself.
            let meta = match fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(e) => {
                    found.unreadable.push(Unreadable {
                        path,
                        error: e.to_string(),
                    });
                    continue;
                }
            };
            let dir_is_empty = if meta.file_type().is_dir() {
                if search.max_depth.is_none_or(|max| depth < max) {
                    pending.push((path.clone(), depth + 1));
                }
                if search.filters.empty {
                    match fs::read_dir(&path) {
                        Ok(mut children) => Some(children.next().is_none()),
                        Err(e) => {
                            found.unreadable.push(Unreadable {
                                path: path.clone(),
                                error: e.to_string(),
                            });
                            None
                        }
                    }
                } else {
                    None
                }
            } else {
                None
            };
            if passes(
                &search.filters,
                &path,
                &entry.file_name(),
                &meta,
                dir_is_empty,
            ) {
                found.paths.push(path);
            }
        }
        while let Some((next, depth)) = pending.pop() {
            match fs::read_dir(&next) {
                Ok(entries) => {
                    current = Some((entries, depth, next));
                    break;
                }
                Err(e) => found.unreadable.push(Unreadable {
                    path: next,
                    error: e.to_string(),
                }),
            }
        }
    }
    found.paths.sort();
    found.unreadable.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

/// True if one entry passes every filter. `dir_is_empty` is `Some` only for folders that
/// could be read.
fn passes(
    filters: &Filters,
    path: &Path,
    name: &OsStr,
    meta: &Metadata,
    dir_is_empty: Option<bool>,
) -> bool {
    let kind = meta.file_type();
    if kind.is_dir() {
        // Folders are only ever listed as empty folders.
        if !filters.empty || dir_is_empty != Some(true) {
            return false;
        }
    } else if filters.empty && !(kind.is_file() && meta.len() == 0) {
        return false;
    }
    if filters
        .name
        .as_ref()
        .is_some_and(|pattern| !pattern.matches(&name.to_string_lossy()))
    {
        return false;
    }
    if filters.min_size.is_some_and(|min| meta.len() < min)
        || filters.max_size.is_some_and(|max| meta.len() > max)
    {
        return false;
    }
    if filters.modified_after.is_some() || filters.modified_before.is_some() {
        let Ok(modified) = meta.modified() else {
            return false;
        };
        if filters.modified_after.is_some_and(|t| modified < t)
            || filters.modified_before.is_some_and(|t| modified > t)
        {
            return false;
        }
    }
    if filters.broken_link && !(kind.is_symlink() && fs::metadata(path).is_err()) {
        return false;
    }
    if filters.odd_permissions
        && !(!kind.is_symlink() && has_odd_permissions(meta.permissions().mode(), kind.is_dir()))
    {
        return false;
    }
    if filters.unportable_name && unportable_reason(name).is_none() {
        return false;
    }
    true
}

/// True if a Unix permission mode looks odd: anyone may write it (a folder with the
/// sticky bit, like `/tmp`, is fine), it runs as its owner or group (setuid or setgid on a
/// file), or its owner cannot read it.
pub fn has_odd_permissions(mode: u32, is_dir: bool) -> bool {
    let world_writable = mode & 0o002 != 0;
    let sticky = mode & 0o1000 != 0;
    let setuid_or_setgid = mode & 0o6000 != 0;
    let owner_cannot_read = mode & 0o400 == 0;
    (world_writable && !(is_dir && sticky)) || (setuid_or_setgid && !is_dir) || owner_cannot_read
}

/// Why a name could not be used on Windows, macOS or a FAT/exFAT drive, or `None` if it
/// can be used everywhere.
pub fn unportable_reason(name: &OsStr) -> Option<&'static str> {
    let Some(name) = name.to_str() else {
        return Some("not valid UTF-8");
    };
    if name.len() > 255 {
        return Some("longer than 255 bytes");
    }
    if name
        .chars()
        .any(|c| matches!(c, '<' | '>' | ':' | '"' | '\\' | '|' | '?' | '*'))
    {
        return Some("contains a character Windows does not allow");
    }
    if name.chars().any(|c| (c as u32) < 32) {
        return Some("contains a control character");
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return Some("ends with a space or a dot");
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    if reserved {
        return Some("a name Windows reserves");
    }
    None
}

/// Wildcard match: `*` is any run of characters, `?` is exactly one.
fn glob_match(pattern: &[char], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    // Where the last `*` was, and where in the name it started matching.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == name[n]) {
            p += 1;
            n += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, n));
            p += 1;
        } else if let Some((sp, sn)) = star {
            p = sp + 1;
            n = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    /// A temporary folder that is removed when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> TempDir {
            static COUNT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "file-finder-test-{}-{}",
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

    fn search(dir: &TempDir, filters: Filters) -> Vec<PathBuf> {
        find(&Search {
            folder: dir.0.clone(),
            max_depth: None,
            filters,
        })
        .expect("search runs")
        .paths
    }

    fn pattern(p: &str) -> Option<NamePattern> {
        Some(NamePattern {
            pattern: p.to_string(),
            case_sensitive: false,
        })
    }

    #[test]
    fn no_filters_lists_every_file_but_not_folders() {
        let dir = TempDir::new();
        let a = dir.file("a.txt", 1);
        let b = dir.file("sub/deeper/b.txt", 1);
        assert_eq!(search(&dir, Filters::default()), vec![a, b]);
    }

    #[test]
    fn max_depth_limits_how_far_down_it_goes() {
        let dir = TempDir::new();
        let a = dir.file("a.txt", 1);
        let b = dir.file("sub/b.txt", 1);
        dir.file("sub/deeper/c.txt", 1);
        let found = |depth| {
            find(&Search {
                folder: dir.0.clone(),
                max_depth: Some(depth),
                filters: Filters::default(),
            })
            .expect("search runs")
            .paths
        };
        assert_eq!(found(0), vec![a.clone()]);
        assert_eq!(found(1), vec![a, b]);
    }

    #[test]
    fn name_filter_uses_wildcards_on_the_name_only() {
        let dir = TempDir::new();
        let a = dir.file("Photo1.JPG", 1);
        dir.file("photo1.png", 1);
        let b = dir.file("jpg-folder/x.jpg", 1);
        assert_eq!(
            search(
                &dir,
                Filters {
                    name: pattern("*.jpg"),
                    ..Filters::default()
                }
            ),
            vec![a, b]
        );
        let case = Some(NamePattern {
            pattern: "*.jpg".into(),
            case_sensitive: true,
        });
        assert_eq!(
            search(
                &dir,
                Filters {
                    name: case,
                    ..Filters::default()
                }
            )
            .len(),
            1
        );
    }

    #[test]
    fn wildcard_matching() {
        let m = |p: &str, n: &str| {
            glob_match(
                &p.chars().collect::<Vec<_>>(),
                &n.chars().collect::<Vec<_>>(),
            )
        };
        assert!(m("*", ""));
        assert!(m("a?c", "abc"));
        assert!(!m("a?c", "ac"));
        assert!(m("*b*b", "abxbb"));
        assert!(!m("*.txt", "a.txt.bak"));
        assert!(m("ä*", "äpfel"));
    }

    #[test]
    fn size_filters() {
        let dir = TempDir::new();
        dir.file("small", 2);
        let mid = dir.file("mid", 10);
        dir.file("big", 100);
        let filters = Filters {
            min_size: Some(5),
            max_size: Some(50),
            ..Filters::default()
        };
        assert_eq!(search(&dir, filters), vec![mid]);
    }

    #[test]
    fn age_filters() {
        let dir = TempDir::new();
        let old = dir.file("old", 1);
        let new = dir.file("new", 1);
        let then = SystemTime::now() - Duration::from_secs(60 * 60 * 24 * 40);
        fs::File::options()
            .write(true)
            .open(&old)
            .and_then(|f| f.set_modified(then))
            .expect("set time");
        let cut = SystemTime::now() - Duration::from_secs(60 * 60 * 24 * 30);
        assert_eq!(
            search(
                &dir,
                Filters {
                    modified_before: Some(cut),
                    ..Filters::default()
                }
            ),
            vec![old]
        );
        assert_eq!(
            search(
                &dir,
                Filters {
                    modified_after: Some(cut),
                    ..Filters::default()
                }
            ),
            vec![new]
        );
    }

    #[test]
    fn empty_filter_finds_empty_files_and_folders() {
        let dir = TempDir::new();
        let empty_file = dir.file("empty.txt", 0);
        dir.file("full.txt", 3);
        let empty_dir = dir.0.join("nothing-here");
        fs::create_dir(&empty_dir).expect("mkdir");
        dir.file("has-stuff/x", 1);
        assert_eq!(
            search(
                &dir,
                Filters {
                    empty: true,
                    ..Filters::default()
                }
            ),
            vec![empty_file, empty_dir]
        );
    }

    #[test]
    fn broken_link_filter_and_links_are_not_followed() {
        let dir = TempDir::new();
        let target = dir.file("real", 1);
        let good = dir.0.join("good-link");
        symlink(&target, &good).expect("link");
        let broken = dir.0.join("broken-link");
        symlink(dir.0.join("gone"), &broken).expect("link");
        // A link to a folder is listed as a link, never walked into.
        let dir_link = dir.0.join("loop");
        symlink(&dir.0, &dir_link).expect("link");

        assert_eq!(
            search(
                &dir,
                Filters {
                    broken_link: true,
                    ..Filters::default()
                }
            ),
            vec![broken.clone()]
        );
        assert_eq!(
            search(&dir, Filters::default()),
            vec![broken, good, dir_link, target]
        );
    }

    #[test]
    fn odd_permissions_filter() {
        let dir = TempDir::new();
        let open = dir.file("world-writable", 1);
        fs::set_permissions(&open, fs::Permissions::from_mode(0o666)).expect("chmod");
        let normal = dir.file("normal", 1);
        fs::set_permissions(&normal, fs::Permissions::from_mode(0o644)).expect("chmod");
        assert_eq!(
            search(
                &dir,
                Filters {
                    odd_permissions: true,
                    ..Filters::default()
                }
            ),
            vec![open]
        );
    }

    #[test]
    fn odd_permission_rules() {
        assert!(!has_odd_permissions(0o644, false));
        assert!(!has_odd_permissions(0o755, true));
        assert!(has_odd_permissions(0o777, true));
        assert!(!has_odd_permissions(0o1777, true));
        assert!(has_odd_permissions(0o4755, false));
        assert!(has_odd_permissions(0o044, false));
    }

    #[test]
    fn unportable_name_filter() {
        let dir = TempDir::new();
        let colon = dir.file("a:b", 1);
        dir.file("fine.txt", 1);
        let bad_bytes = dir.0.join(OsStr::from_bytes(b"bad\xff"));
        fs::write(&bad_bytes, b"x").expect("write");
        let mut expected = vec![colon, bad_bytes];
        expected.sort();
        assert_eq!(
            search(
                &dir,
                Filters {
                    unportable_name: true,
                    ..Filters::default()
                }
            ),
            expected
        );
    }

    #[test]
    fn unportable_name_rules() {
        let r = |n: &str| unportable_reason(OsStr::new(n));
        assert_eq!(r("notes.txt"), None);
        assert_eq!(r("console.txt"), None);
        assert_eq!(r("COM0"), None);
        assert!(r("con").is_some());
        assert!(r("Aux.txt").is_some());
        assert!(r("LPT3.log").is_some());
        assert!(r("what?").is_some());
        assert!(r("trailing.").is_some());
        assert!(r("trailing ").is_some());
        assert!(r("tab\there").is_some());
        assert!(r(&"x".repeat(256)).is_some());
    }

    #[test]
    fn filters_combine() {
        let dir = TempDir::new();
        let hit = dir.file("big.log", 50);
        dir.file("small.log", 1);
        dir.file("big.txt", 50);
        let filters = Filters {
            name: pattern("*.log"),
            min_size: Some(10),
            ..Filters::default()
        };
        assert_eq!(search(&dir, filters), vec![hit]);
    }

    #[test]
    fn missing_folder_or_file_is_an_error() {
        let dir = TempDir::new();
        let file = dir.file("f", 1);
        let missing = Search {
            folder: dir.0.join("nope"),
            max_depth: None,
            filters: Filters::default(),
        };
        assert!(matches!(find(&missing), Err(FindError::Folder { .. })));
        let not_dir = Search {
            folder: file,
            max_depth: None,
            filters: Filters::default(),
        };
        assert!(matches!(find(&not_dir), Err(FindError::NotAFolder(_))));
    }
}
