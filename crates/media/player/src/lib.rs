//! Play a local file and report playback activity as it occurs.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod jobs;
mod mpv;

#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Play {
        file: PathBuf,
        start_ms: u64,
        captions: Option<Captions>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Captions {
    Subtitles(PathBuf),
    Lyrics(PathBuf),
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub file: PathBuf,
    pub action: Action,
    pub position_ms: u64,
    pub time_ms: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Played,
    Paused,
    Skipped { from_ms: u64 },
    Stopped,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    Input { path: PathBuf, source: io::Error },
    Busy,
    Playback(String),
    Io(io::Error),
    Record(serde_json::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::Input { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Busy => f.write_str("another playback job is active"),
            Self::Playback(message) => f.write_str(message),
            Self::Io(error) => error.fmt(f),
            Self::Record(error) => write!(f, "invalid playback job record: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Input { source, .. } | Self::Io(source) => Some(source),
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

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let days = ctx.setting("job_memory_days").unwrap_or_else(|| "7".into());
    let retention = days
        .parse::<u64>()
        .ok()
        .and_then(|days| days.checked_mul(86_400))
        .map(Duration::from_secs)
        .ok_or(Error::InvalidSetting {
            name: "job_memory_days",
            value: days,
        })?;
    let library = ctx
        .setting("libmpv_path")
        .unwrap_or_else(|| "libmpv.so.2".into());
    if library.trim().is_empty()
        || library.contains('\0')
        || (library.contains('/') && !Path::new(&library).is_absolute())
    {
        return Err(Error::InvalidSetting {
            name: "libmpv_path",
            value: library,
        });
    }

    let data = ctx.data_dir().to_path_buf();
    let jobs = data.join("jobs");
    fs::create_dir_all(&jobs)?;
    let _lock = jobs::lock(&jobs)?;
    fs::File::open(&data)?.sync_all()?;
    jobs::prune(&data, &jobs, retention, ctx)?;
    let record = jobs.join(jobs::key(ctx.job_id()));
    if let Some(reply) = jobs::reply(&record)? {
        return reply.map_err(Error::Playback);
    }

    let Request::Play {
        file,
        start_ms,
        captions,
    } = request;
    let file = local_file(&file)?;
    let mut warnings = Vec::new();
    let captions = captions.and_then(|captions| {
        let path = match captions {
            Captions::Subtitles(path) | Captions::Lyrics(path) => path,
        };
        match local_file(&path) {
            Ok(path) => Some(path),
            Err(error) => {
                warn(ctx, &mut warnings, format!("Skipped captions: {error}"));
                None
            }
        }
    });

    if ctx.stopping() {
        return Ok(response(&file, Action::Stopped, start_ms, &warnings));
    }
    let mut player =
        mpv::Player::new(&library, start_ms, captions.is_some()).map_err(Error::Playback)?;
    // Audio and picture cannot be rolled back after a crash. Reserve the ID
    // before playback so an uncertain session cannot start a second time.
    jobs::save(
        &record,
        &Err("playback was interrupted before its reply was saved".into()),
    )?;
    let reply = play(
        &mut player,
        &file,
        start_ms,
        captions.as_deref(),
        warnings,
        ctx,
    );
    drop(player);
    jobs::save(&record, &reply)?;
    reply.map_err(Error::Playback)
}

fn local_file(path: &Path) -> Result<PathBuf, Error> {
    let check = || {
        let absolute = path.canonicalize()?;
        if !fs::metadata(&absolute)?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a local file",
            ));
        }
        if absolute.to_str().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a UTF-8 path",
            ));
        }
        Ok(absolute)
    };
    check().map_err(|source| Error::Input {
        path: path.into(),
        source,
    })
}

fn warn(ctx: &mut dyn Ctx<Response>, warnings: &mut Vec<String>, message: String) {
    ctx.log(Level::Yellow, &message);
    warnings.push(message);
}

fn response(file: &Path, action: Action, position_ms: u64, warnings: &[String]) -> Response {
    let time_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_millis().try_into().unwrap_or(u64::MAX));
    Response {
        file: file.into(),
        action,
        position_ms,
        time_ms,
        warnings: warnings.to_vec(),
    }
}

fn play(
    player: &mut mpv::Player,
    file: &Path,
    start_ms: u64,
    mut captions: Option<&Path>,
    mut warnings: Vec<String>,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, String> {
    player.load(file)?;
    let mut position = start_ms;
    let mut duration = None;
    let mut playing = false;
    let mut paused = false;
    let mut seek_from = None;

    while !ctx.stopping() {
        let event = player.wait()?;
        match event {
            mpv::Event::Loaded => {
                ctx.progress();
                if let Some(path) = captions.take() {
                    if let Err(error) = player.captions(path) {
                        warn(
                            ctx,
                            &mut warnings,
                            format!("Skipped captions {}: {error}", path.display()),
                        );
                    }
                    player.resume()?;
                }
            }
            mpv::Event::Seek if playing => {
                seek_from.get_or_insert(position);
            }
            mpv::Event::End { eof } => {
                if eof {
                    position = duration.unwrap_or(position);
                }
                break;
            }
            _ => {}
        }

        duration = player.duration_ms().or(duration);
        let current = player.position_ms().unwrap_or(position);
        if current != position {
            ctx.progress();
        }
        position = current;
        let action = if event == mpv::Event::Restart && !playing {
            playing = true;
            Some(Action::Played)
        } else if event == mpv::Event::Restart
            && let Some(from_ms) = seek_from.take()
        {
            Some(Action::Skipped { from_ms })
        } else {
            None
        };
        if let Some(action) = action {
            report(ctx, file, action, position, &warnings);
        }
        if playing
            && let Some(currently_paused) = player.paused()
            && paused != currently_paused
        {
            paused = currently_paused;
            let action = if paused {
                Action::Paused
            } else {
                Action::Played
            };
            report(ctx, file, action, position, &warnings);
        }
    }
    ctx.progress();
    ctx.log(
        Level::Info,
        &format!("Stopped playback of {}", file.display()),
    );
    Ok(response(file, Action::Stopped, position, &warnings))
}

fn report(
    ctx: &mut dyn Ctx<Response>,
    file: &Path,
    action: Action,
    position: u64,
    warnings: &[String],
) {
    ctx.progress();
    ctx.log(
        Level::Info,
        &format!("{action:?} {} at {position} ms", file.display()),
    );
    ctx.emit(response(file, action, position, warnings));
}
