//! Read the desktop's XBEL history without changing it.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

mod xbel;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    List,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentFile {
    /// The URI as recorded in XBEL, with XML escapes resolved.
    pub uri: String,
    pub opened_ms: i64,
    pub app: String,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub files: Vec<RecentFile>,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub enum Error {
    InvalidFileSetting(String),
    Open { path: PathBuf, source: io::Error },
    InvalidXbel(&'static str),
    Xml(quick_xml::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFileSetting(value) => write!(f, "invalid file setting {value:?}"),
            Self::Open { path, source } => write!(f, "cannot open {}: {source}", path.display()),
            Self::InvalidXbel(reason) => write!(f, "invalid XBEL: {reason}"),
            Self::Xml(source) => write!(f, "cannot read XBEL: {source}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Open { source, .. } => Some(source),
            Self::Xml(source) => Some(source),
            _ => None,
        }
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let source = source_path(ctx);
    let mut response = Response::default();
    clean_temps(source.as_deref().ok(), ctx, &mut response);
    let path = source?;
    if ctx.stopping() {
        return Ok(response);
    }

    match request {
        Request::List => {
            let file = File::open(&path).map_err(|source| Error::Open { path, source })?;
            xbel::read(BufReader::new(file), ctx, &mut response)?;
            Ok(response)
        }
    }
}

fn source_path(ctx: &dyn Ctx<Response>) -> Result<PathBuf, Error> {
    let value = ctx
        .setting("file")
        .unwrap_or_else(|| "~/.local/share/recently-used.xbel".into());
    if value.trim().is_empty() || value.contains('\0') {
        return Err(Error::InvalidFileSetting(value));
    }
    if let Some(rest) = value.strip_prefix("~/") {
        return std::env::home_dir()
            .filter(|path| path.is_absolute())
            .map(|path| path.join(rest.trim_start_matches('/')))
            .ok_or(Error::InvalidFileSetting(value));
    }
    if value.starts_with('~') {
        return Err(Error::InvalidFileSetting(value));
    }
    Ok(ctx.data_dir().join(value))
}

fn warn(ctx: &mut dyn Ctx<Response>, response: &mut Response, message: String) {
    ctx.log(Level::Yellow, &message);
    response.warnings.push(message);
}

fn clean_temps(source: Option<&Path>, ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    let folder = ctx.data_dir().to_path_buf();
    let source = source.and_then(|path| path.canonicalize().ok());
    let now = SystemTime::now();
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) => {
            warn(
                ctx,
                response,
                format!("Cannot read {}: {error}", folder.display()),
            );
            return;
        }
    };
    for entry in entries {
        if ctx.stopping() {
            return;
        }
        ctx.progress();
        let result = (|| {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let is_temp = name
                .strip_prefix('.')
                .and_then(|name| name.split_once(".tmp-"))
                .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
            if !is_temp || !entry.file_type()?.is_file() {
                return Ok(());
            }
            let modified = entry.metadata()?.modified()?;
            if now
                .duration_since(modified)
                .is_ok_and(|age| age > Duration::from_secs(3600))
            {
                let path = entry.path();
                if source.as_ref().is_some_and(|source| {
                    path.canonicalize()
                        .as_ref()
                        .is_ok_and(|path| path == source)
                }) {
                    return Ok(());
                }
                fs::remove_file(path)?;
                ctx.log(Level::Info, &format!("Removed old temp file {name:?}"));
            }
            Ok::<_, io::Error>(())
        })();
        if let Err(error) = result
            && error.kind() != io::ErrorKind::NotFound
        {
            warn(
                ctx,
                response,
                format!("Cannot clean temp files in {}: {error}", folder.display()),
            );
        }
    }
}

#[cfg(test)]
mod tests;
