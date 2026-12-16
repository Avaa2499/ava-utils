//! Extract text and reading statistics from local documents.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const OUTPUT_LIMIT: u64 = 64 * 1024 * 1024;

mod archive;
mod markup;
#[cfg(test)]
mod tests;
mod tools;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Extract {
        path: PathBuf,
        words_per_minute: Option<u64>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Text {
        text: String,
        word_count: u64,
        reading_time_ms: u64,
        warnings: Vec<String>,
    },
    NeedsOcr,
}

#[derive(Debug)]
pub enum Error {
    UnsupportedFormat(PathBuf),
    InvalidReadingSpeed,
    InvalidSetting { name: &'static str, value: String },
    InvalidDocument(String),
    ToolFailed { tool: String, reason: String },
    Stopped,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFormat(path) => {
                write!(f, "unsupported document format: {}", path.display())
            }
            Self::InvalidReadingSpeed => f.write_str("words per minute must be greater than zero"),
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::InvalidDocument(reason) => write!(f, "invalid document: {reason}"),
            Self::ToolFailed { tool, reason } => write!(f, "{tool}: {reason}"),
            Self::Stopped => f.write_str("text extraction stopped"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    clean_temps(ctx)?;
    let Request::Extract {
        path,
        words_per_minute,
    } = request;
    let speed = words_per_minute.unwrap_or(230);
    if speed == 0 {
        return Err(Error::InvalidReadingSpeed);
    }
    let tools = tools::Tools::read_settings(ctx)?;
    check_stop(ctx)?;
    let suffix = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    if !matches!(
        suffix.as_deref(),
        Some(
            "pdf" | "doc" | "docx" | "odt" | "html" | "htm" | "xhtml" | "epub" | "md" | "markdown"
        )
    ) {
        return Err(Error::UnsupportedFormat(path));
    }
    let result = extract(
        &path,
        suffix.as_deref().unwrap_or_default(),
        speed,
        &tools,
        ctx,
    );
    if let Err(error) = &result
        && !matches!(error, Error::Stopped)
    {
        ctx.log(
            Level::Yellow,
            &format!("Cannot read {}: {error}", path.display()),
        );
    }
    result
}

fn extract(
    path: &Path,
    suffix: &str,
    speed: u64,
    tools: &tools::Tools,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let path = path.canonicalize()?;
    if !path.metadata()?.is_file() {
        return Err(invalid("expected a regular file"));
    }
    ctx.progress();

    let mut warnings = Vec::new();
    let text = match suffix {
        "pdf" => {
            let text = tools.pdf_text(&path, ctx)?;
            if text.trim().is_empty() && tools.pdf_has_images(&path, ctx)? {
                ctx.log(Level::Info, "PDF contains images and needs OCR");
                return Ok(Response::NeedsOcr);
            }
            text.replace('\u{c}', "\n\n")
        }
        "doc" => tools.legacy_word(&path, ctx)?,
        "docx" | "odt" => archive::office(File::open(path)?, suffix, ctx)?,
        "epub" => archive::epub(File::open(path)?, &mut warnings, ctx)?,
        "html" | "htm" | "xhtml" => markup::html(&read_text(File::open(path)?, ctx)?, ctx)?,
        "md" | "markdown" => markup::markdown(&read_text(File::open(path)?, ctx)?, ctx)?,
        _ => return Err(Error::UnsupportedFormat(path)),
    };
    let text = text.trim().to_owned();
    let mut word_count = 0u64;
    for line in text.lines() {
        step(ctx)?;
        word_count += line
            .split_whitespace()
            .filter(|word| word.chars().any(char::is_alphanumeric))
            .count() as u64;
    }
    let millis = (u128::from(word_count) * 60_000).div_ceil(u128::from(speed));
    let reading_time_ms =
        u64::try_from(millis).map_err(|_| invalid("reading time exceeds the output range"))?;
    Ok(Response::Text {
        text,
        word_count,
        reading_time_ms,
        warnings,
    })
}

fn invalid(reason: impl fmt::Display) -> Error {
    Error::InvalidDocument(reason.to_string())
}

fn check_stop(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    Ok(())
}

fn step(ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
    check_stop(ctx)?;
    ctx.progress();
    Ok(())
}

fn read_text(reader: impl Read, ctx: &mut dyn Ctx<Response>) -> Result<String, Error> {
    decode(read_bytes(reader, ctx)?)
}

fn read_bytes(mut reader: impl Read, ctx: &mut dyn Ctx<Response>) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    let mut chunk = [0; 64 * 1024];
    loop {
        check_stop(ctx)?;
        let count = reader.read(&mut chunk)?;
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..count]);
        ctx.progress();
    }
    Ok(bytes)
}

fn decode(bytes: Vec<u8>) -> Result<String, Error> {
    let text = String::from_utf8(bytes).map_err(invalid)?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

fn clean_temps(ctx: &mut dyn Ctx<Response>) -> io::Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(ctx.data_dir())? {
        let entry = entry?;
        ctx.progress();
        let name = entry.file_name();
        let is_temp = name
            .to_str()
            .and_then(|name| name.strip_prefix('.'))
            .and_then(|name| name.split_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
        if !is_temp || !entry.file_type()?.is_file() {
            continue;
        }
        if now
            .duration_since(entry.metadata()?.modified()?)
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
