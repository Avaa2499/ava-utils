//! Inspect file headers without changing the input files.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

mod exiftool;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Probe {
        paths: Vec<PathBuf>,
        only_problems: bool,
    },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub files: Vec<FileReport>,
    pub stopped: bool,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct FileReport {
    pub path: PathBuf,
    /// Absent when the header type could not be established.
    pub file_type: Option<String>,
    pub mime_type: Option<String>,
    pub extension_mismatch: bool,
    pub unreadable: Option<String>,
    /// EXIF date taken as Unix milliseconds, when an offset is available.
    /// The original local date is kept in the header tags.
    pub date_taken_ms: Option<i64>,
    /// Group-qualified header tags, including technical facts, EXIF and embedded tags.
    pub tags: BTreeMap<String, Value>,
}

impl FileReport {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            file_type: None,
            mime_type: None,
            extension_mismatch: false,
            unreadable: None,
            date_taken_ms: None,
            tags: BTreeMap::new(),
        }
    }
}

#[derive(Debug)]
pub enum Error {
    NoPaths,
    InvalidToolPath(String),
    StartTool(io::Error),
    Cleanup(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPaths => f.write_str("probe needs at least one file"),
            Self::InvalidToolPath(path) => write!(f, "invalid exiftool_path {path:?}"),
            Self::StartTool(error) => write!(f, "cannot start ExifTool: {error}"),
            Self::Cleanup(error) => write!(f, "cannot clean metadata-probe data folder: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::StartTool(error) | Self::Cleanup(error) => Some(error),
            _ => None,
        }
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    clean_temps(ctx).map_err(Error::Cleanup)?;
    let Request::Probe {
        paths,
        only_problems,
    } = request;
    if paths.is_empty() {
        return Err(Error::NoPaths);
    }

    let tool = ctx
        .setting("exiftool_path")
        .unwrap_or_else(|| "exiftool".into());
    if tool.trim().is_empty() || tool.contains('\0') {
        return Err(Error::InvalidToolPath(tool));
    }

    let mut files = Vec::new();
    let mut stopped = false;
    for path in paths {
        if ctx.stopping() {
            stopped = true;
            break;
        }
        ctx.progress();
        let mut report = FileReport::new(path);
        match read_header(&report.path) {
            Ok((_, Some(tags))) => exiftool::describe(&mut report, tags),
            Ok((input, None)) => match exiftool::read(&tool, &input, ctx)? {
                exiftool::Outcome::Stopped => {
                    stopped = true;
                    break;
                }
                exiftool::Outcome::Read(tags) => exiftool::describe(&mut report, tags),
                exiftool::Outcome::Unreadable(reason) => report.unreadable = Some(reason),
            },
            Err(error) => report.unreadable = Some(error.to_string()),
        }
        if let Some(reason) = &report.unreadable {
            ctx.log(
                Level::Yellow,
                &format!("Cannot read headers of {:?}: {reason}", report.path),
            );
        }
        if !only_problems || report.unreadable.is_some() || report.extension_mismatch {
            files.push(report);
        }
    }
    Ok(Response { files, stopped })
}

fn read_header(path: &Path) -> io::Result<(PathBuf, Option<BTreeMap<String, Value>>)> {
    let input = path.canonicalize()?;
    if !input.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    // The opening content line identifies a card or calendar. Leave the entries alone.
    let mut prefix = Vec::new();
    fs::File::open(&input)?.take(64).read_to_end(&mut prefix)?;
    let tags = card_type(&prefix).map(|(kind, extension, mime)| {
        BTreeMap::from([
            ("File:FileType".into(), Value::from(kind)),
            ("File:FileTypeExtension".into(), Value::from(extension)),
            ("File:MIMEType".into(), Value::from(mime)),
        ])
    });
    Ok((input, tags))
}

fn card_type(prefix: &[u8]) -> Option<(&'static str, &'static str, &'static str)> {
    let end = prefix.iter().position(|byte| *byte == b'\n')?;
    let line = &prefix[..end];
    let line = std::str::from_utf8(line)
        .ok()?
        .trim_start_matches('\u{feff}');
    let line = cards::parse_line(line.trim_end_matches('\r')).ok()?;
    if line.name != "BEGIN" || line.group.is_some() || !line.params.is_empty() {
        return None;
    }
    if line.value.eq_ignore_ascii_case("VCARD") {
        Some(("VCard", "VCF", "text/vcard"))
    } else if line.value.eq_ignore_ascii_case("VCALENDAR") {
        Some(("ICS", "ICS", "text/calendar"))
    } else {
        None
    }
}

fn clean_temps(ctx: &mut dyn Ctx<Response>) -> io::Result<()> {
    // This read-only crate owns no data subfolders.
    for entry in fs::read_dir(ctx.data_dir())? {
        let entry = entry?;
        let name = entry.file_name();
        let is_temp = name
            .to_str()
            .and_then(|name| name.strip_prefix('.'))
            .and_then(|name| name.split_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
        if !is_temp {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if metadata.is_file()
            && metadata
                .modified()?
                .elapsed()
                .is_ok_and(|age| age > Duration::from_secs(3600))
        {
            match fs::remove_file(entry.path()) {
                Ok(()) => ctx.log(Level::Info, &format!("Removed old temp file {name:?}")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}
