//! Download files from HTTP and HTTPS URLs.

mod files;
mod transfer;

#[cfg(test)]
mod tests;

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use ureq::http::Uri;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Get { url: String },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    #[cfg_attr(unix, serde(with = "files::native_path"))]
    pub path: PathBuf,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub enum Error {
    InvalidUrl,
    InvalidSetting { name: &'static str, value: String },
    Stopped,
    Download { attempts: u64, reason: String },
    Record(serde_json::Error),
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl => f.write_str("expected an HTTP or HTTPS URL"),
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::Stopped => f.write_str("download stopped"),
            Self::Download { attempts, reason } => {
                write!(f, "download failed after {attempts} attempts: {reason}")
            }
            Self::Record(error) => write!(f, "download record: {error}"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Record(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Record(error)
    }
}

struct Settings {
    folder: PathBuf,
    attempts: u64,
    delay: Duration,
    connect: Duration,
    read: Duration,
    part_age: Duration,
    job_age: Duration,
}

impl Settings {
    fn read(ctx: &dyn Ctx<Response>) -> Result<Self, Error> {
        let folder = ctx.setting("folder").unwrap_or_else(|| "downloads".into());
        if folder.trim().is_empty() || folder.contains('\0') {
            return Err(Error::InvalidSetting {
                name: "folder",
                value: folder,
            });
        }
        let number = |name, default, unit: u64, min| {
            let Some(value) = ctx.setting(name) else {
                return Ok(default * unit);
            };
            value
                .parse::<u64>()
                .ok()
                .filter(|&n| n >= min)
                .and_then(|n| n.checked_mul(unit))
                .ok_or(Error::InvalidSetting { name, value })
        };
        let duration =
            |name, default, unit, min| number(name, default, unit, min).map(Duration::from_secs);
        let timeout = |name, default| {
            let seconds = duration(name, default, 1, 1)?;
            Instant::now()
                .checked_add(seconds)
                .map(|_| seconds)
                .ok_or_else(|| Error::InvalidSetting {
                    name,
                    value: seconds.as_secs().to_string(),
                })
        };
        Ok(Self {
            folder: ctx.data_dir().join(folder),
            attempts: number("max_attempts", 5, 1, 1)?,
            delay: duration("retry_delay_secs", 1, 1, 0)?,
            connect: timeout("connect_timeout_secs", 30)?,
            read: timeout("read_timeout_secs", 60)?,
            part_age: duration("part_expiry_hours", 24, 3_600, 0)?,
            job_age: duration("job_memory_days", 7, 86_400, 0)?,
        })
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let settings = Settings::read(ctx)?;
    let data = ctx.data_dir().to_owned();
    let jobs = data.join("jobs");
    fs::create_dir_all(&jobs)?;
    let jobs = jobs.canonicalize()?;
    let _lock = files::lock(&jobs, ctx)?;
    files::recover(&jobs, ctx)?;
    let protected = files::failed_parts(&jobs)?;
    let mut warnings = Vec::new();
    let data = data.canonicalize()?;
    files::prune(
        &jobs,
        Some(settings.job_age),
        settings.part_age,
        &protected,
        ctx,
        &mut warnings,
    )?;
    if data != jobs {
        files::prune(
            &data,
            None,
            settings.part_age,
            &protected,
            ctx,
            &mut warnings,
        )?;
    }

    let key = files::job_key(ctx.job_id());
    let reply = files::read_record(&jobs.join(&key))?;
    if reply.is_none() {
        fs::create_dir_all(&settings.folder)?;
    }
    let folder = match settings.folder.canonicalize() {
        Ok(folder) => folder,
        Err(error) => {
            if let Some(reply) = reply {
                if error.kind() != io::ErrorKind::NotFound {
                    ctx.log(
                        Level::Yellow,
                        &format!("Skipped {}: {error}", settings.folder.display()),
                    );
                }
                return Ok(reply);
            }
            return Err(error.into());
        }
    };
    if folder != jobs && folder != data {
        files::prune(
            &folder,
            None,
            settings.part_age,
            &protected,
            ctx,
            &mut warnings,
        )?;
    }
    if let Some(reply) = reply {
        return Ok(reply);
    }

    let Request::Get { url } = request;
    let uri = parse_url(&url)?;
    let part = transfer::Part::new(&folder, &uri);
    let path = files::destination(&folder, &uri)?;
    let config = ureq::config::Config::builder()
        .proxy(None)
        .timeout_resolve(Some(settings.connect))
        .timeout_connect(Some(settings.connect))
        .timeout_per_read(Some(settings.read))
        .timeout_per_write(Some(settings.connect))
        .http_status_as_error(false)
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let mut delay = settings.delay;
    let mut attempt = 1;
    loop {
        check_stop(ctx)?;
        let failure = match part.fetch(&agent, &uri, ctx)? {
            Ok(()) => {
                return files::publish(&jobs, key, part.path, Response { path, warnings }, ctx);
            }
            Err(failure) => failure,
        };
        if attempt == settings.attempts || !failure.retry {
            return Err(Error::Download {
                attempts: attempt,
                reason: failure.reason,
            });
        }
        let warning = format!("Attempt {attempt} failed: {}", failure.reason);
        ctx.log(Level::Yellow, &warning);
        warnings.push(warning);
        wait(delay, ctx)?;
        delay = delay.saturating_mul(2);
        attempt += 1;
    }
}

fn parse_url(url: &str) -> Result<Uri, Error> {
    let uri: Uri = url
        .split('#')
        .next()
        .ok_or(Error::InvalidUrl)?
        .parse()
        .map_err(|_| Error::InvalidUrl)?;
    if !matches!(uri.scheme_str(), Some("http" | "https"))
        || uri.host().is_none_or(str::is_empty)
        || uri
            .authority()
            .is_some_and(|authority| authority.as_str().contains('@'))
    {
        return Err(Error::InvalidUrl);
    }
    Ok(uri)
}

fn check_stop(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        Err(Error::Stopped)
    } else {
        Ok(())
    }
}

fn wait(delay: Duration, ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    let started = Instant::now();
    loop {
        check_stop(ctx)?;
        let left = delay.saturating_sub(started.elapsed());
        if left.is_zero() {
            return Ok(());
        }
        thread::sleep(left.min(Duration::from_millis(100)));
    }
}

fn fingerprint(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
