//! Downloads a file from a URL.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! Takes a [`DownloadRequest`] (a URL and the downloads folder) and gives a
//! [`Downloaded`] (the path of the finished file). While a download is running the bytes
//! go to a `.<name>.part` file in the same folder; only a complete download is renamed to
//! its final name, so a half-written file never sits under the final name. A part file
//! left behind by a broken download is resumed (HTTP `Range`) on the next try.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

/// Name used when neither the request nor the URL gives a usable file name.
pub const FALLBACK_FILE_NAME: &str = "download";

/// What to download, and where to put it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadRequest {
    /// The `http://` or `https://` URL to fetch.
    pub url: String,
    /// The downloads folder. It must already exist.
    pub dest_dir: PathBuf,
    /// The file name to save as. `None` takes it from the last part of the URL path.
    pub file_name: Option<String>,
    /// How often to retry and how long to wait.
    pub retry: RetryPolicy,
}

impl DownloadRequest {
    /// A request with the default [`RetryPolicy`] and the name taken from the URL.
    pub fn new(url: impl Into<String>, dest_dir: impl Into<PathBuf>) -> Self {
        Self {
            url: url.into(),
            dest_dir: dest_dir.into(),
            file_name: None,
            retry: RetryPolicy::default(),
        }
    }
}

/// Retry and timeout settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Total tries, the first one included. `0` is treated as `1`.
    pub max_attempts: u32,
    /// Wait before the first retry; doubles after each further failed try.
    pub delay: Duration,
    /// Give up connecting after this long.
    pub connect_timeout: Duration,
    /// Give up when no bytes arrive for this long (while waiting for the reply or the body).
    pub read_timeout: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 5,
            delay: Duration::from_secs(1),
            connect_timeout: Duration::from_secs(30),
            read_timeout: Duration::from_secs(60),
        }
    }
}

/// A finished download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Downloaded {
    /// Where the complete file now is.
    pub path: PathBuf,
    /// Its size in bytes.
    pub bytes: u64,
    /// True when part of it came from an earlier, broken try.
    pub resumed: bool,
    /// How many tries it took.
    pub attempts: u32,
}

/// Why a download failed.
#[derive(Debug)]
pub enum DownloadError {
    /// The URL is not an `http://` or `https://` URL.
    InvalidUrl(String),
    /// The requested file name is empty, `.`/`..`, or contains a path separator or NUL.
    BadFileName(String),
    /// The downloads folder does not exist or is not a folder.
    DestDirMissing(PathBuf),
    /// The server answered with an error status that retrying will not fix (e.g. 404).
    Status(u16),
    /// Every try failed; this is the last failure (network error or retryable status).
    GaveUp {
        /// Number of tries made.
        attempts: u32,
        /// What went wrong on the last try.
        last: String,
    },
    /// Reading or writing a local file failed.
    Io {
        /// The file involved.
        path: PathBuf,
        /// The underlying error.
        source: io::Error,
    },
}

impl fmt::Display for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(u) => write!(f, "not an http(s) URL: {u}"),
            Self::BadFileName(n) => write!(f, "unusable file name: {n:?}"),
            Self::DestDirMissing(p) => write!(f, "downloads folder missing: {}", p.display()),
            Self::Status(s) => write!(f, "server answered HTTP {s}"),
            Self::GaveUp { attempts, last } => {
                write!(f, "gave up after {attempts} tries: {last}")
            }
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
        }
    }
}

impl std::error::Error for DownloadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Downloads `req.url` into `req.dest_dir`, retrying and resuming as needed.
///
/// If a file with the chosen name already exists, the new file gets a free name such as
/// `name (1).ext`; nothing is ever overwritten.
pub fn download(req: &DownloadRequest) -> Result<Downloaded, DownloadError> {
    if !has_http_scheme(&req.url) {
        return Err(DownloadError::InvalidUrl(req.url.clone()));
    }
    let name = match &req.file_name {
        Some(n) if is_safe_file_name(n) => n.clone(),
        Some(n) => return Err(DownloadError::BadFileName(n.clone())),
        None => file_name_from_url(&req.url),
    };
    if !req.dest_dir.is_dir() {
        return Err(DownloadError::DestDirMissing(req.dest_dir.clone()));
    }
    let part = req.dest_dir.join(format!(".{name}.part"));

    let agent = make_agent(&req.retry);
    let max = req.retry.max_attempts.max(1);
    let mut delay = req.retry.delay;
    let mut resumed = false;
    let mut last = String::new();
    for attempt in 1..=max {
        if attempt > 1 {
            thread::sleep(delay);
            delay = delay.saturating_mul(2);
        }
        match try_once(&agent, &req.url, &part) {
            Ok(outcome) => {
                resumed |= outcome.resumed;
                let path = finish(&part, &req.dest_dir, &name)?;
                return Ok(Downloaded {
                    path,
                    bytes: outcome.bytes,
                    resumed,
                    attempts: attempt,
                });
            }
            Err(Failure::Fatal(e)) => return Err(e),
            Err(Failure::Retry { reason, resumed: r }) => {
                resumed |= r;
                last = reason;
            }
        }
    }
    Err(DownloadError::GaveUp {
        attempts: max,
        last,
    })
}

/// Takes a file name from the last segment of the URL path (percent-decoded).
/// Falls back to [`FALLBACK_FILE_NAME`] when there is none or it is unsafe.
pub fn file_name_from_url(url: &str) -> String {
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

fn make_agent(policy: &RetryPolicy) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(policy.connect_timeout))
        .timeout_recv_response(Some(policy.read_timeout))
        .timeout_per_read(Some(policy.read_timeout))
        .build()
        .new_agent()
}

struct Outcome {
    bytes: u64,
    resumed: bool,
}

enum Failure {
    Fatal(DownloadError),
    Retry { reason: String, resumed: bool },
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> Failure + '_ {
    move |source| {
        Failure::Fatal(DownloadError::Io {
            path: path.to_path_buf(),
            source,
        })
    }
}

fn try_once(agent: &ureq::Agent, url: &str, part: &Path) -> Result<Outcome, Failure> {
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
        return Err(Failure::Retry {
            reason: "server refused resume range (416), starting over".into(),
            resumed: false,
        });
    }
    if matches!(status, 408 | 429) || status >= 500 {
        return Err(Failure::Retry {
            reason: format!("HTTP {status}"),
            resumed: false,
        });
    }
    if !(200..300).contains(&status) {
        return Err(Failure::Fatal(DownloadError::Status(status)));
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
    let start = if resuming { have } else { 0 };

    let mut reader = response.into_body().into_reader();
    let mut buf = vec![0u8; 64 * 1024];
    let mut written = start;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                // Keep what arrived; the next try resumes from here.
                let _ = file.flush();
                return Err(Failure::Retry {
                    reason: format!("connection broke after {written} bytes: {e}"),
                    resumed: resuming,
                });
            }
        };
        file.write_all(&buf[..n]).map_err(io_err(part))?;
        written += n as u64;
    }
    file.sync_all().map_err(io_err(part))?;
    Ok(Outcome {
        bytes: written,
        resumed: resuming,
    })
}

fn retry_or_fatal(e: ureq::Error) -> Failure {
    match e {
        ureq::Error::BadUri(u) => Failure::Fatal(DownloadError::InvalidUrl(u)),
        other => Failure::Retry {
            reason: other.to_string(),
            resumed: false,
        },
    }
}

/// Parses the start offset out of `bytes START-END/TOTAL`.
fn content_range_start(v: &str) -> Option<u64> {
    let rest = v.trim().strip_prefix("bytes")?.trim_start();
    let (start, _) = rest.split_once('-')?;
    start.trim().parse().ok()
}

/// Renames the complete part file to the first free name in the folder.
fn finish(part: &Path, dir: &Path, name: &str) -> Result<PathBuf, DownloadError> {
    let target = free_name(dir, name);
    fs::rename(part, &target).map_err(|source| DownloadError::Io {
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
    let mut n = 1u32;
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
