//! Report connection state and measure internet download speed.

use au_core::Ctx;
use std::{fmt, io};

mod jobs;
mod watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Watch,
    Speed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    State {
        /// NetworkManager's cached internet status. None means unknown.
        online: Option<bool>,
        links: Vec<Link>,
        warnings: Vec<String>,
    },
    Speed {
        bytes: u64,
        elapsed_ms: u64,
        bits_per_second: u64,
    },
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Link {
    pub interface: String,
    pub kind: LinkKind,
    pub bits_per_second: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LinkKind {
    Wired,
    WiFi,
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Setting(&'static str),
    NetworkManager(String),
    Transfer(String),
    Interrupted,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Setting(name) => write!(f, "Invalid setting {name}"),
            Self::NetworkManager(message) => write!(f, "NetworkManager: {message}"),
            Self::Transfer(message) => write!(f, "Speed test: {message}"),
            Self::Interrupted => f.write_str("The previous speed test was interrupted"),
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
    let data = ctx.data_dir().to_path_buf();
    jobs::prune(&data, None, ctx)?;
    jobs::prune(&data.join("jobs"), None, ctx)?;
    if ctx.stopping() {
        return Ok(Response::Stopped);
    }
    match request {
        Request::Watch => watch::run(ctx),
        Request::Speed => jobs::run(&data.join("jobs"), ctx),
    }
}

#[cfg(test)]
mod tests;
