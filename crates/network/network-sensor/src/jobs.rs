use au_core::{Ctx, Level};
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use crate::{Error, Response};

const SPEED_URL: &str = "https://speed.cloudflare.com/__down?bytes=10000000";
const DAY_SECONDS: u64 = 86_400;

pub(super) fn prune(
    folder: &Path,
    retention: Option<Duration>,
    ctx: &mut dyn Ctx<Response>,
) -> io::Result<()> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let now = SystemTime::now();
    for entry in entries {
        ctx.progress();
        let entry = entry?;
        let filename = entry.file_name();
        let Some(name) = filename.to_str() else {
            continue;
        };
        let temp = name
            .strip_prefix('.')
            .and_then(|name| name.split_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
        let age = if temp {
            Duration::from_secs(3_600)
        } else if let Some(retention) = retention
            && name.strip_suffix(".job").is_some_and(|key| {
                key.len() == 64 && key.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        {
            retention
        } else {
            continue;
        };
        if !entry.file_type()?.is_file() {
            continue;
        }
        let remove = || -> io::Result<bool> {
            if now
                .duration_since(entry.metadata()?.modified()?)
                .is_ok_and(|elapsed| elapsed > age)
            {
                fs::remove_file(entry.path())?;
                return Ok(true);
            }
            Ok(false)
        };
        match remove() {
            Ok(true) if temp => {
                ctx.log(Level::Info, &format!("Removed stale temporary file {name}"))
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

pub(super) fn run(folder: &Path, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let retention = ctx
        .setting("job_memory_days")
        .unwrap_or_else(|| "7".into())
        .parse::<u64>()
        .ok()
        .filter(|days| *days > 0)
        .and_then(|days| days.checked_mul(DAY_SECONDS))
        .ok_or(Error::Setting("job_memory_days"))?;

    fs::create_dir_all(folder)?;
    // Serialize record updates and pruning across speed requests.
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(folder.join(".lock"))?;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) => {
                if ctx.stopping() {
                    return Ok(Response::Stopped);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    prune(folder, Some(Duration::from_secs(retention)), ctx)?;
    let digest = ring::digest::digest(&ring::digest::SHA256, ctx.job_id().as_bytes());
    let mut key = String::with_capacity(68);
    for byte in digest.as_ref() {
        write!(key, "{byte:02x}").map_err(io::Error::other)?;
    }
    key.push_str(".job");
    let record = folder.join(&key);
    match fs::read_to_string(&record) {
        Ok(saved) => return replay(&saved),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }

    let url = ctx
        .setting("speed_url")
        .unwrap_or_else(|| SPEED_URL.into())
        .parse::<ureq::http::Uri>()
        .ok()
        .filter(|uri| matches!(uri.scheme_str(), Some("http" | "https")) && uri.host().is_some())
        .ok_or(Error::Setting("speed_url"))?;
    if ctx.stopping() {
        return Ok(Response::Stopped);
    }

    // A crash during the GET or before its reply is saved must never send a second GET.
    save(folder, &key, "started")?;
    ctx.log(Level::Info, "Started download speed test");
    let result = measure(url, ctx);
    let saved = match &result {
        Ok(Response::Speed {
            bytes,
            elapsed_ms,
            bits_per_second,
        }) => {
            format!("speed\n{bytes} {elapsed_ms} {bits_per_second}")
        }
        Ok(Response::Stopped) => "stopped".into(),
        Err(Error::Transfer(message)) => format!("error\n{message}"),
        _ => return Err(io::Error::other("Unexpected speed test result").into()),
    };
    save(folder, &key, &saved)?;
    result
}

fn measure(url: ureq::http::Uri, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let transfer_error = |error: &dyn std::error::Error| Error::Transfer(error.to_string());
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(5)))
        .proxy(None)
        .max_redirects(0)
        .build()
        .into();
    let start = Instant::now();
    let mut response = agent
        .get(url)
        .header("Cache-Control", "no-cache")
        .call()
        .map_err(|error| transfer_error(&error))?;
    if !response.status().is_success() {
        return Err(Error::Transfer(format!("HTTP {}", response.status())));
    }
    let mut reader = response.body_mut().as_reader();
    let mut buffer = [0; 64 * 1024];
    let mut bytes = 0_u64;
    while !ctx.stopping() {
        let count = reader
            .read(&mut buffer)
            .map_err(|error| transfer_error(&error))?;
        if count == 0 {
            if bytes == 0 {
                return Err(Error::Transfer("No test data received".into()));
            }
            let elapsed = start.elapsed();
            let elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
            let rate = u128::from(bytes) * 8_000_000_000 / elapsed.as_nanos().max(1);
            return Ok(Response::Speed {
                bytes,
                elapsed_ms,
                bits_per_second: u64::try_from(rate).unwrap_or(u64::MAX),
            });
        }
        bytes = bytes.saturating_add(count as u64);
        ctx.progress();
    }
    Ok(Response::Stopped)
}

fn replay(saved: &str) -> Result<Response, Error> {
    match saved {
        "started" => Err(Error::Interrupted),
        "stopped" => Ok(Response::Stopped),
        _ => {
            if let Some(message) = saved.strip_prefix("error\n") {
                return Err(Error::Transfer(message.into()));
            }
            if let Some(fields) = saved.strip_prefix("speed\n") {
                let mut numbers = fields
                    .split_whitespace()
                    .map(|number| number.parse::<u64>());
                if let (Some(Ok(bytes)), Some(Ok(elapsed_ms)), Some(Ok(bits_per_second)), None) = (
                    numbers.next(),
                    numbers.next(),
                    numbers.next(),
                    numbers.next(),
                ) {
                    return Ok(Response::Speed {
                        bytes,
                        elapsed_ms,
                        bits_per_second,
                    });
                }
            }
            Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid speed test record").into())
        }
    }
}

fn save(folder: &Path, key: &str, data: &str) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (temp, mut file) = loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = folder.join(format!(".{key}.tmp-{}-{sequence}", std::process::id()));
        match OpenOptions::new().create_new(true).write(true).open(&temp) {
            Ok(file) => break (temp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        file.write_all(data.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, folder.join(key))?;
        File::open(folder)?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
