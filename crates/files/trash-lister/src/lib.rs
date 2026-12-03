//! Lists what is in the trash and when each item was deleted.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! It reads trash folders laid out as the freedesktop.org trash spec says (as KDE uses):
//! each trash folder has `files/` (the trashed items) and `info/` (one `.trashinfo` file
//! per item, with its original path and deletion date). It only reads; nothing is
//! restored, moved or removed.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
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
