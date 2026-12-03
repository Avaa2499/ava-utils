//! Find files using names and filesystem metadata.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, DirEntry, Metadata, ReadDir};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Find { folder: PathBuf, filters: Filters },
}

/// All selected filters must match. Bounds are inclusive.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Filters {
    /// A base name pattern. `*` matches any text and `?` matches one character.
    pub name: Option<String>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    pub modified_after_ms: Option<i64>,
    pub modified_before_ms: Option<i64>,
    /// Match zero-byte regular files.
    pub empty: bool,
    /// Match symbolic links whose targets are missing.
    pub broken_link: bool,
    /// On Unix, match world-writable entries or entries with special mode bits.
    pub odd_permissions: bool,
    /// Match names that cannot be used as Windows file names or are invalid UTF-8.
    pub unportable_name: bool,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub paths: Vec<PathBuf>,
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub path: PathBuf,
    pub error: String,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    InvalidRange(&'static str),
    Io { path: PathBuf, source: io::Error },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::InvalidRange(filter) => write!(f, "reversed {filter} bounds"),
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let mut response = Response::default();
    cleanup(ctx, &mut response);
    let value = ctx
        .setting("case_sensitive")
        .unwrap_or_else(|| "false".into());
    let case_sensitive = value.parse::<bool>().map_err(|_| Error::InvalidSetting {
        name: "case_sensitive",
        value,
    })?;
    let Request::Find { folder, filters } = request;
    if filters
        .min_size
        .zip(filters.max_size)
        .is_some_and(|(min, max)| min > max)
    {
        return Err(Error::InvalidRange("size"));
    }
    if filters
        .modified_after_ms
        .zip(filters.modified_before_ms)
        .is_some_and(|(min, max)| min > max)
    {
        return Err(Error::InvalidRange("modified time"));
    }
    if ctx.stopping() {
        return Ok(response);
    }

    let folder = fs::canonicalize(&folder).map_err(|source| Error::Io {
        path: folder,
        source,
    })?;
    let entries = fs::read_dir(&folder).map_err(|source| Error::Io {
        path: folder.clone(),
        source,
    })?;
    let pattern = filters
        .name
        .as_deref()
        .map(|name| name.chars().collect::<Vec<_>>());
    walk(
        folder,
        entries,
        ctx,
        &mut response,
        &mut |entry, metadata| {
            let filename = entry.file_name();
            let name = filename.to_str();
            if pattern.as_ref().is_some_and(|pattern| {
                let name: Vec<char> = filename.to_string_lossy().chars().collect();
                !matches_pattern(pattern, &name, case_sensitive)
            }) || (filters.unportable_name && name.is_some_and(portable_name))
            {
                return Ok(false);
            }
            matches_metadata(&entry.path(), metadata, &filters)
        },
        Visit::Find,
    );
    response.paths.sort();
    response
        .skipped
        .sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.error.cmp(&b.error)));
    Ok(response)
}

fn matches_metadata(path: &Path, metadata: &Metadata, filters: &Filters) -> io::Result<bool> {
    let size = metadata.len();
    if (filters.empty && !(metadata.is_file() && size == 0))
        || filters.min_size.is_some_and(|min| size < min)
        || filters.max_size.is_some_and(|max| size > max)
        || (filters.odd_permissions && !odd_permissions(metadata))
    {
        return Ok(false);
    }
    if filters.modified_after_ms.is_some() || filters.modified_before_ms.is_some() {
        let time = modified_ms(metadata.modified()?);
        if filters.modified_after_ms.is_some_and(|min| time < min)
            || filters.modified_before_ms.is_some_and(|max| time > max)
        {
            return Ok(false);
        }
    }
    if filters.broken_link {
        if !metadata.is_symlink() {
            return Ok(false);
        }
        return match fs::metadata(path) {
            Ok(_) => Ok(false),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(true)
            }
            Err(error) => Err(error),
        };
    }
    Ok(true)
}

fn modified_ms(time: SystemTime) -> i64 {
    let milliseconds = match time.duration_since(UNIX_EPOCH) {
        Ok(age) => age.as_millis() as i128,
        Err(error) => -(error.duration().as_nanos().div_ceil(1_000_000) as i128),
    };
    milliseconds.clamp(i64::MIN.into(), i64::MAX.into()) as i64
}

#[cfg(unix)]
fn odd_permissions(metadata: &Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o7002 != 0
}

#[cfg(not(unix))]
fn odd_permissions(_: &Metadata) -> bool {
    false
}

fn portable_name(name: &str) -> bool {
    if name.ends_with([' ', '.'])
        || name.encode_utf16().count() > 255
        || name
            .chars()
            .any(|ch| ch <= '\u{1f}' || "<>:\"/\\|?*".contains(ch))
    {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let stem = stem.to_ascii_uppercase();
    !(matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            }))
}

fn matches_pattern(mut pattern: &[char], mut name: &[char], case_sensitive: bool) -> bool {
    let mut after_star = None;
    while let Some((&ch, rest)) = name.split_first() {
        match pattern.split_first() {
            Some(('*', remaining)) => {
                after_star = Some((remaining, name));
                pattern = remaining;
            }
            Some((&expected, remaining))
                if expected == '?'
                    || expected == ch
                    || (!case_sensitive && expected.to_lowercase().eq(ch.to_lowercase())) =>
            {
                pattern = remaining;
                name = rest;
            }
            _ => {
                // Let the last star consume one more character, then try its suffix again.
                let Some((remaining, [_, rest @ ..])) = after_star else {
                    return false;
                };
                after_star = Some((remaining, rest));
                pattern = remaining;
                name = rest;
            }
        }
    }
    pattern.iter().all(|&ch| ch == '*')
}

enum Visit {
    Find,
    Cleanup,
}

fn walk(
    folder: PathBuf,
    entries: ReadDir,
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
    visit: &mut dyn FnMut(&DirEntry, &Metadata) -> io::Result<bool>,
    purpose: Visit,
) {
    let mut stack = vec![(folder, entries)];
    while !ctx.stopping() {
        let Some((dir, entries)) = stack.last_mut() else {
            break;
        };
        let entry = match entries.next() {
            None => {
                stack.pop();
                continue;
            }
            Some(Ok(entry)) => entry,
            Some(Err(error)) => {
                ctx.progress();
                skip(dir.clone(), error, ctx, response);
                continue;
            }
        };
        ctx.progress();
        let path = entry.path();
        let result = (|| {
            let kind = entry.file_type()?;
            if kind.is_dir() {
                stack.push((path.clone(), fs::read_dir(&path)?));
                return Ok(false);
            }
            let eligible = match purpose {
                Visit::Find => kind.is_file() || kind.is_symlink(),
                Visit::Cleanup => kind.is_file() && temp_name(&entry),
            };
            if eligible {
                // DirEntry metadata describes the entry itself, even for a symlink.
                visit(&entry, &entry.metadata()?)
            } else {
                Ok(false)
            }
        })();
        match result {
            Ok(true) => match purpose {
                Visit::Find => response.paths.push(path),
                Visit::Cleanup => ctx.log(
                    Level::Info,
                    &format!("Removed old temp file {}", path.display()),
                ),
            },
            Ok(false) => {}
            Err(error) => skip(path, error, ctx, response),
        }
    }
}

fn cleanup(ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    let folder = ctx.data_dir().to_path_buf();
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) => {
            skip(folder, error, ctx, response);
            return;
        }
    };
    let now = SystemTime::now();
    walk(
        folder,
        entries,
        ctx,
        response,
        &mut |entry, metadata| {
            if now
                .duration_since(metadata.modified()?)
                .is_ok_and(|age| age > Duration::from_secs(3_600))
            {
                match fs::remove_file(entry.path()) {
                    Ok(()) => return Ok(true),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
            Ok(false)
        },
        Visit::Cleanup,
    );
}

fn temp_name(entry: &DirEntry) -> bool {
    entry
        .file_name()
        .to_str()
        .and_then(|name| name.strip_prefix('.'))
        .and_then(|name| name.split_once(".tmp-"))
        .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty())
}

fn skip(path: PathBuf, error: io::Error, ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    ctx.log(
        Level::Yellow,
        &format!("Skipped {}: {error}", path.display()),
    );
    response.skipped.push(Skipped {
        path,
        error: error.to_string(),
    });
}
