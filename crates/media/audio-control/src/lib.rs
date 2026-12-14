//! Set the volume, mute, and switch the sound output and input through PipeWire.

use au_core::Ctx;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io;
use std::process::ExitStatus;
use std::time::Duration;

mod jobs;
mod pipewire;
#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    State,
    Volume { percent: u8 },
    Mute { muted: bool },
    MicMute { muted: bool },
    Output { device: String },
    Input { device: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: u32,
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Active {
    pub device: Device,
    pub volume_percent: u32,
    pub muted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub output: Option<Active>,
    pub input: Option<Active>,
    pub outputs: Vec<Device>,
    pub inputs: Vec<Device>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    State(State),
    Volume { percent: u8 },
    Mute { muted: bool },
    MicMute { muted: bool },
    Output(Device),
    Input(Device),
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    InvalidVolume { percent: u8, max: u8 },
    NoDevice(String),
    AmbiguousDevice { query: String, matches: Vec<String> },
    ToolMissing { tool: String, error: io::Error },
    ToolFailed { tool: String, status: ExitStatus },
    BadOutput { tool: String, reason: String },
    InvalidRecord,
    Stopped,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::InvalidVolume { percent, max } => {
                write!(f, "volume must be from 0 to {max} percent, not {percent}")
            }
            Self::NoDevice(query) => write!(f, "no audio device matches {query:?}"),
            Self::AmbiguousDevice { query, matches } => {
                write!(
                    f,
                    "{query:?} matches several devices: {}",
                    matches.join(", ")
                )
            }
            Self::ToolMissing { tool, error } => write!(f, "cannot start {tool}: {error}"),
            Self::ToolFailed { tool, status } => write!(f, "{tool} failed: {status}"),
            Self::BadOutput { tool, reason } => {
                write!(f, "unreadable output from {tool}: {reason}")
            }
            Self::InvalidRecord => f.write_str("invalid audio-control job record"),
            Self::Stopped => f.write_str("audio-control job stopped"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ToolMissing { error, .. } | Self::Io(error) => Some(error),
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
    let days = setting(ctx, "job_memory_days", "7");
    let retention = days
        .parse::<u64>()
        .ok()
        .and_then(|days| days.checked_mul(86_400))
        .map(Duration::from_secs)
        .ok_or(Error::InvalidSetting {
            name: "job_memory_days",
            value: days,
        })?;
    let tools = pipewire::Tools::from_settings(ctx)?;
    let jobs = jobs::Jobs::open(ctx, retention)?;
    if let Request::Volume { percent } = request {
        let name = "allow_volume_boost";
        let value = setting(ctx, name, "false");
        let boost = value
            .parse::<bool>()
            .map_err(|_| Error::InvalidSetting { name, value })?;
        let max = if boost { 150 } else { 100 };
        if percent > max {
            return Err(Error::InvalidVolume { percent, max });
        }
    }
    if request == Request::State {
        drop(jobs);
        return tools.state(ctx).map(Response::State);
    }

    let record = jobs.record(ctx.job_id());
    if let Some(reply) = record.load()? {
        return Ok(reply);
    }
    let reply = match request {
        Request::State => return tools.state(ctx).map(Response::State),
        Request::Volume { percent } => {
            tools.set_volume(percent, ctx)?;
            Response::Volume { percent }
        }
        Request::Mute { muted } => {
            tools.set_mute("@DEFAULT_AUDIO_SINK@", muted, ctx)?;
            Response::Mute { muted }
        }
        Request::MicMute { muted } => {
            tools.set_mute("@DEFAULT_AUDIO_SOURCE@", muted, ctx)?;
            Response::MicMute { muted }
        }
        Request::Output { device } => Response::Output(tools.switch(true, &device, ctx)?),
        Request::Input { device } => Response::Input(tools.switch(false, &device, ctx)?),
    };
    record.store(&reply)?;
    Ok(reply)
}

fn setting(ctx: &dyn Ctx<Response>, name: &str, default: &str) -> String {
    ctx.setting(name).unwrap_or_else(|| default.into())
}

fn check_stopping(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    Ok(())
}
