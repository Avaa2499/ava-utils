//! Measure loudness and silence in the first audio stream of a local file.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, SystemTime};

mod report;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Measure { input: PathBuf },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Response {
    /// Programme loudness in LUFS. FFmpeg reports -70 when the gate admits no blocks.
    pub integrated_lufs: f64,
    pub loudness_range_lu: f64,
    pub timeline: Vec<LoudnessSample>,
    pub silences: Vec<Silence>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct LoudnessSample {
    /// End of the measurement window, in milliseconds from the start of the audio.
    pub offset_ms: u64,
    /// Loudness over 400 ms, when that window is full.
    pub momentary_lufs: Option<f64>,
    /// Loudness over 3 seconds, when that window is full.
    pub short_term_lufs: Option<f64>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Silence {
    pub start_offset_ms: u64,
    pub end_offset_ms: u64,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting(String),
    NotAFile(PathBuf),
    Io(io::Error),
    Launch(io::Error),
    Decode { status: ExitStatus, detail: String },
    InvalidReport,
    Stopped,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting(value) => write!(f, "invalid ffmpeg setting {value:?}"),
            Self::NotAFile(path) => write!(f, "expected an audio file: {}", path.display()),
            Self::Io(error) => error.fmt(f),
            Self::Launch(error) => write!(f, "cannot start FFmpeg: {error}"),
            Self::Decode { status, detail } => write!(f, "FFmpeg failed ({status}): {detail}"),
            Self::InvalidReport => f.write_str("FFmpeg returned an incomplete or invalid report"),
            Self::Stopped => f.write_str("loudness measurement stopped"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) | Self::Launch(error) => Some(error),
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
    let ffmpeg = ctx.setting("ffmpeg").unwrap_or_else(|| "ffmpeg".into());
    if ffmpeg.trim().is_empty() || ffmpeg.contains('\0') {
        return Err(Error::InvalidSetting(ffmpeg));
    }

    let Request::Measure { input } = request;
    let input = input
        .canonicalize()
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", input.display())))?;
    if !input.metadata()?.is_file() {
        return Err(Error::NotAFile(input));
    }
    if ctx.stopping() {
        return Err(Error::Stopped);
    }

    // A socket pair lets the read time out so the job can stop even when FFmpeg is quiet.
    let (reader, writer) = UnixStream::pair()?;
    reader.set_read_timeout(Some(Duration::from_millis(100)))?;
    let mut child = Command::new(ffmpeg)
        .env_remove("FFREPORT")
        .env("AV_LOG_FORCE_NOCOLOR", "1")
        .env("LC_ALL", "C")
        .args([
            "-hide_banner",
            "-nostats",
            "-nostdin",
            "-loglevel",
            "info",
            "-xerror",
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(input)
        .args([
            "-map",
            "0:a:0",
            "-af",
            "asetpts=N/SR/TB,ebur128,silencedetect=noise=-50dB:d=0.2",
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(OwnedFd::from(writer)))
        .spawn()
        .map_err(Error::Launch)?;
    let result = read_report(reader, &mut child, ctx);
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn read_report(
    reader: UnixStream,
    child: &mut Child,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let mut reader = BufReader::new(reader);
    let mut bytes = Vec::new();
    let mut report = report::Report::default();
    let mut detail = String::new();
    loop {
        if ctx.stopping() {
            return Err(Error::Stopped);
        }
        match reader.read_until(b'\n', &mut bytes) {
            Ok(0) if bytes.is_empty() => break,
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(error) => return Err(error.into()),
        }
        let line = String::from_utf8_lossy(&bytes);
        if report.read_line(line.trim(), ctx) {
            detail.clear();
            detail.extend(line.trim().chars().take(512));
        }
        bytes.clear();
    }
    loop {
        if ctx.stopping() {
            return Err(Error::Stopped);
        }
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err(Error::Decode { status, detail });
            }
            let response = report.finish()?;
            ctx.progress();
            return Ok(response);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn clean_temps(ctx: &mut dyn Ctx<Response>) -> io::Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(ctx.data_dir())? {
        let entry = entry?;
        ctx.progress();
        let name = entry.file_name();
        if is_temp(&name.to_string_lossy())
            && entry.file_type()?.is_file()
            && now
                .duration_since(entry.metadata()?.modified()?)
                .is_ok_and(|age| age > Duration::from_secs(3_600))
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

fn is_temp(name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|name| name.split_once(".tmp-"))
        .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty())
}
