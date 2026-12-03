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

/// The local path of a `file://` address, with `%XX` escapes decoded.
pub fn file_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None; // another machine's file
    }
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let bytes = percent_decode(rest)?;
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(bytes).ok().map(PathBuf::from)
    }
}

fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

/// Parses an ISO 8601 date and time such as `2024-03-05T14:07:09.123456Z` or
/// `2024-03-05T14:07:09+01:00` into seconds since 1970 (fractions dropped).
pub fn parse_time(s: &str) -> Option<UnixTime> {
    let s = s.trim();
    let num = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = s.get(range)?;
        if part.bytes().all(|b| b.is_ascii_digit()) {
            part.parse().ok()
        } else {
            None
        }
    };
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') {
        return None;
    }
    if b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut rest = &s[19..];
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        rest = &frac[digits..];
    }
    let offset = match rest {
        "Z" | "z" | "" => 0,
        _ => {
            let sign = match rest.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let hm = &rest[1..];
            let (h, m) = match hm.len() {
                5 if hm.as_bytes()[2] == b':' => (&hm[0..2], &hm[3..5]),
                4 => (&hm[0..2], &hm[2..4]),
                2 => (hm, "00"),
                _ => return None,
            };
            let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
            if h > 23 || m > 59 {
                return None;
            }
            sign * (h * 3600 + m * 60)
        }
    };
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_times() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("2024-03-05T14:07:09Z"), Some(1_709_647_629));
        assert_eq!(parse_time("2024-03-05T14:07:09.999999Z"), Some(1_709_647_629));
        assert_eq!(parse_time("2024-03-05T15:07:09+01:00"), Some(1_709_647_629));
        assert_eq!(parse_time("2024-03-05T13:07:09-0100"), Some(1_709_647_629));
        assert_eq!(parse_time("2024-02-29T00:00:00Z"), Some(1_709_164_800));
        assert_eq!(parse_time("2023-02-29T00:00:00Z"), None);
        assert_eq!(parse_time("2024-13-01T00:00:00Z"), None);
        assert_eq!(parse_time("not a date"), None);
        assert_eq!(parse_time("2024-03-05T14:07:09Q"), None);
    }

    #[test]
    fn decodes_file_uris() {
        assert_eq!(file_path("file:///a/b%C3%A9.txt"), Some(PathBuf::from("/a/bé.txt")));
        assert_eq!(file_path("file://localhost/a"), Some(PathBuf::from("/a")));
        assert_eq!(file_path("file://other/a"), None);
        assert_eq!(file_path("file:///a%2"), None);
        assert_eq!(file_path("https://x/a"), None);
    }
}
