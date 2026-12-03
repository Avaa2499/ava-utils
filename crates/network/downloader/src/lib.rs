//! Downloads a file from a URL. See README.md for the rules.
//!
//! While a download is running the bytes go to a `.<name>.part` file in the downloads
//! folder; only a complete download is renamed to its final name, so a half-written file
//! never sits under the final name. A part file left behind by a broken download is
//! resumed (HTTP `Range`) on the next try. Part files not changed for `part_expiry_hours`
//! are deleted at the start of each job.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime};

use au_core::{Ctx, Level};

/// Name used when the URL gives no usable file name.
const FALLBACK_FILE_NAME: &str = "download";

/// Size of one chunk read from the network; `progress()` is called once per chunk.
const CHUNK: usize = 64 * 1024;

/// One variant per command in `manifest.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Download the `http://` or `https://` URL into the downloads folder.
    Get { url: String },
}

/// The finished download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// Absolute path of the complete file.
    pub path: PathBuf,
}

/// Why a download failed.
#[derive(Debug)]
pub enum Error {
    /// The URL is not an `http://` or `https://` URL.
    InvalidUrl(String),
    /// A setting has a value that cannot be used.
    BadSetting { name: String, value: String },
    /// The server answered with an error status that retrying will not fix (e.g. 404).
    Status(u16),
    /// Every try failed; this is the last failure (network error or retryable status).
    GaveUp { attempts: u64, last: String },
    /// Reading or writing a local file failed.
    Io { path: PathBuf, source: io::Error },
    /// The crate was asked to stop; the part file stays for a later resume.
    Stopped,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(u) => write!(f, "not an http(s) URL: {u}"),
            Self::BadSetting { name, value } => write!(f, "bad setting {name} = {value:?}"),
            Self::Status(s) => write!(f, "server answered HTTP {s}"),
            Self::GaveUp { attempts, last } => {
                write!(f, "gave up after {attempts} tries: {last}")
            }
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Stopped => write!(f, "stopped before the download finished"),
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

/// The crate's one door.
pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    match request {
        Request::Get { url } => get(&url, ctx),
    }
}

/// Settings, read from `ctx` with the manifest defaults.
struct Settings {
    folder: PathBuf,
    max_attempts: u64,
    retry_delay: Duration,
    connect_timeout: Duration,
    read_timeout: Duration,
    part_expiry: Duration,
}

impl Settings {
    fn read(ctx: &dyn Ctx<Response>) -> Result<Self, Error> {
        let folder = PathBuf::from(ctx.setting("folder").unwrap_or_else(|| "downloads".into()));
        let folder = ctx.data_dir().join(folder);
        let folder = std::path::absolute(&folder).map_err(|source| Error::Io {
            path: folder.clone(),
            source,
        })?;
        Ok(Self {
            folder,
            max_attempts: number(ctx, "max_attempts", 5)?.max(1),
            retry_delay: Duration::from_secs(number(ctx, "retry_delay_secs", 1)?),
            connect_timeout: Duration::from_secs(number(ctx, "connect_timeout_secs", 30)?),
            read_timeout: Duration::from_secs(number(ctx, "read_timeout_secs", 60)?),
            part_expiry: Duration::from_secs(
                number(ctx, "part_expiry_hours", 24)?.saturating_mul(3600),
            ),
        })
    }
}

fn number(ctx: &dyn Ctx<Response>, name: &str, default: u64) -> Result<u64, Error> {
    match ctx.setting(name) {
        None => Ok(default),
        Some(v) => v.trim().parse().map_err(|_| Error::BadSetting {
            name: name.into(),
            value: v,
        }),
    }
}

/// Downloads `url` into the downloads folder, retrying and resuming as needed.
///
/// If a file with the chosen name already exists, the new file gets a free name such as
/// `name (1).ext`; nothing is ever overwritten.
fn get(url: &str, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    if !has_http_scheme(url) {
        return Err(Error::InvalidUrl(url.into()));
    }
    let settings = Settings::read(ctx)?;
    let dir = &settings.folder;
    fs::create_dir_all(dir).map_err(|source| Error::Io {
        path: dir.clone(),
        source,
    })?;
    expire_parts(dir, settings.part_expiry, ctx);
    let name = file_name_from_url(url);
    let part = dir.join(format!(".{name}.part"));

    let agent = make_agent(&settings);
    let mut delay = settings.retry_delay;
    let mut last = String::new();
    for attempt in 1..=settings.max_attempts {
        if attempt > 1 {
            thread::sleep(delay);
            delay = delay.saturating_mul(2);
        }
        if ctx.stopping() {
            return Err(Error::Stopped);
        }
        match try_once(&agent, url, &part, ctx) {
            Ok(()) => {
                let path = finish(&part, dir, &name)?;
                return Ok(Response { path });
            }
            Err(Failure::Fatal(e)) => return Err(e),
            Err(Failure::Retry(reason)) => last = reason,
        }
    }
    Err(Error::GaveUp {
        attempts: settings.max_attempts,
        last,
    })
}

/// Deletes part files in `dir` not changed for longer than `max_age`. Problems are logged,
/// never fatal: a leftover that can't be removed only costs disk space.
fn expire_parts(dir: &Path, max_age: Duration, ctx: &mut dyn Ctx<Response>) {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            ctx.log(Level::Yellow, &format!("{}: {e}", dir.display()));
            return;
        }
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with('.') && name.ends_with(".part")) {
            continue;
        }
        let path = entry.path();
        let Ok(modified) = entry.metadata().and_then(|m| m.modified()) else {
            continue;
        };
        if now.duration_since(modified).unwrap_or_default() <= max_age {
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => ctx.log(
                Level::Info,
                &format!("deleted expired part file {}", path.display()),
            ),
            Err(e) => ctx.log(Level::Yellow, &format!("{}: {e}", path.display())),
        }
    }
}

/// Takes a file name from the last segment of the URL path (percent-decoded).
/// Falls back to [`FALLBACK_FILE_NAME`] when there is none or it is unsafe.
fn file_name_from_url(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let path = rest.split_once('/').map_or("", |(_, p)| p);
    let last = path.rsplit('/').next().unwrap_or("");
    let decoded = percent_decode(last);
    if is_safe_file_name(&decoded) {
        decoded
    } else {
        FALLBACK_FILE_NAME.to_string()
    }
}

fn has_http_scheme(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    ["http://", "https://"]
        .iter()
        .any(|p| lower.starts_with(p) && lower.len() > p.len())
}

fn is_safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', '\0'])
        && name.len() <= 200
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(h), Some(l)) = (
                bytes.get(i + 1).and_then(|b| hex(*b)),
                bytes.get(i + 2).and_then(|b| hex(*b)),
            )
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

fn make_agent(settings: &Settings) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(settings.connect_timeout))
        .timeout_recv_response(Some(settings.read_timeout))
        .timeout_per_read(Some(settings.read_timeout))
        .build()
        .new_agent()
}

enum Failure {
    Fatal(Error),
    Retry(String),
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> Failure + '_ {
    move |source| {
        Failure::Fatal(Error::Io {
            path: path.to_path_buf(),
            source,
        })
    }
}

fn try_once(
    agent: &ureq::Agent,
    url: &str,
    part: &Path,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Failure> {
    let have = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    let mut request = agent.get(url);
    if have > 0 {
        request = request.header("Range", format!("bytes={have}-"));
    }
    let response = request.call().map_err(retry_or_fatal)?;
    let status = response.status().as_u16();

    if status == 416 && have > 0 {
        // The part file does not fit what the server has now: start over.
        fs::remove_file(part).map_err(io_err(part))?;
        return Err(Failure::Retry(
            "server refused resume range (416), starting over".into(),
        ));
    }
    if matches!(status, 408 | 429) || status >= 500 {
        return Err(Failure::Retry(format!("HTTP {status}")));
    }
    if !(200..300).contains(&status) {
        return Err(Failure::Fatal(Error::Status(status)));
    }

    let resuming = have > 0
        && status == 206
        && response
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .and_then(content_range_start)
            == Some(have);

    let mut file = if resuming {
        OpenOptions::new().append(true).open(part)
    } else {
        File::create(part)
    }
    .map_err(io_err(part))?;

    let mut reader = response.into_body().into_reader();
    let mut buf = vec![0u8; CHUNK];
    let mut written: u64 = if resuming { have } else { 0 };
    loop {
        if ctx.stopping() {
            let _ = file.flush();
            return Err(Failure::Fatal(Error::Stopped));
        }
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                // Keep what arrived; the next try resumes from here.
                let _ = file.flush();
                return Err(Failure::Retry(format!(
                    "connection broke after {written} bytes: {e}"
                )));
            }
        };
        file.write_all(&buf[..n]).map_err(io_err(part))?;
        written += n as u64;
        ctx.progress();
    }
    file.sync_all().map_err(io_err(part))?;
    Ok(())
}

fn retry_or_fatal(e: ureq::Error) -> Failure {
    match e {
        ureq::Error::BadUri(u) => Failure::Fatal(Error::InvalidUrl(u)),
        other => Failure::Retry(other.to_string()),
    }
}

/// Parses the start offset out of `bytes START-END/TOTAL`.
fn content_range_start(v: &str) -> Option<u64> {
    let rest = v.trim().strip_prefix("bytes")?.trim_start();
    let (start, _) = rest.split_once('-')?;
    start.trim().parse().ok()
}

/// Renames the complete part file to the first free name in the folder.
fn finish(part: &Path, dir: &Path, name: &str) -> Result<PathBuf, Error> {
    let target = free_name(dir, name);
    fs::rename(part, &target).map_err(|source| Error::Io {
        path: target.clone(),
        source,
    })?;
    Ok(target)
}

fn free_name(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    let mut n: u64 = 1;
    loop {
        let candidate = dir.join(format!("{stem} ({n}){ext}"));
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests;
