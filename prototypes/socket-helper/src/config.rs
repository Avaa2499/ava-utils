//! What a node is told when it starts, and what it reports back.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Every timing the helper uses. All configurable so tests can run in
/// milliseconds.
#[derive(Debug, Clone)]
pub struct Timings {
    /// Receiver: how often it says "still working" on an unfinished message.
    pub still_working_every: Duration,
    /// Sender: silence (no "received" or "still working") before yellow.
    pub yellow_after: Duration,
    /// Sender: silence before orange.
    pub orange_after: Duration,
    /// Sender: silence before red.
    pub red_after: Duration,
    /// Sender: extra slack added to each warning threshold, so a
    /// "still working" that is on time but a few ms late does not count as
    /// missed (with the defaults, yellow_after equals still_working_every).
    pub grace: Duration,
    /// Sender: how often it checks for missed "still working".
    pub check_every: Duration,
    /// How long to wait for the first frame (hello / welcome) on a new
    /// connection before giving up on it.
    pub hello_timeout: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        Timings {
            still_working_every: Duration::from_secs(10),
            yellow_after: Duration::from_secs(10),
            orange_after: Duration::from_secs(20),
            red_after: Duration::from_secs(30),
            grace: Duration::from_secs(1),
            check_every: Duration::from_millis(500),
            hello_timeout: Duration::from_secs(5),
        }
    }
}

/// Which way a connection points, seen from this node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The peer is a crate this node uses (it sends to us).
    Uses,
    /// The peer is a crate that uses this node (we send to it).
    UsedBy,
}

/// Warning level for a message whose receiver went quiet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Only recorded.
    Yellow,
    /// Only recorded.
    Orange,
    /// Reported to crash-reporter (in the prototype: to the sink).
    Red,
}

/// What a node reports to its sink. The sink is where a logging crate and
/// crash-reporter would plug in later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Connected {
        peer: String,
        side: Side,
    },
    Disconnected {
        peer: String,
        side: Side,
    },
    /// The receiver `peer` said "received" for message `id`.
    Received {
        peer: String,
        id: u64,
    },
    /// The receiver `peer` said "done" for message `id`; the copy is dropped.
    Done {
        peer: String,
        id: u64,
    },
    /// The receiver `peer` missed "still working" for message `id`.
    Warning {
        peer: String,
        id: u64,
        level: Level,
    },
}

pub type Sink = Arc<dyn Fn(Event) + Send + Sync>;

/// Configuration for one node (one crate's talking part).
#[derive(Clone)]
pub struct Config {
    pub name: String,
    /// Folder that holds every crate's socket file.
    pub base_dir: PathBuf,
    /// Crates this one uses (it receives their output).
    pub uses: Vec<String>,
    /// Crates that use this one (they receive its output).
    pub used_by: Vec<String>,
    pub timings: Timings,
    pub sink: Option<Sink>,
}

impl Config {
    /// A config with the default base folder (see [`default_base_dir`]).
    /// If that cannot be found, `base_dir` is left empty and
    /// [`crate::Node::start`] fails.
    pub fn new(name: impl Into<String>) -> Config {
        Config {
            name: name.into(),
            base_dir: default_base_dir().unwrap_or_default(),
            uses: Vec::new(),
            used_by: Vec::new(),
            timings: Timings::default(),
            sink: None,
        }
    }

    pub fn base_dir(mut self, dir: impl Into<PathBuf>) -> Config {
        self.base_dir = dir.into();
        self
    }

    pub fn uses<S: Into<String>>(mut self, names: impl IntoIterator<Item = S>) -> Config {
        self.uses = names.into_iter().map(Into::into).collect();
        self
    }

    pub fn used_by<S: Into<String>>(mut self, names: impl IntoIterator<Item = S>) -> Config {
        self.used_by = names.into_iter().map(Into::into).collect();
        self
    }

    pub fn timings(mut self, timings: Timings) -> Config {
        self.timings = timings;
        self
    }

    pub fn sink(mut self, sink: impl Fn(Event) + Send + Sync + 'static) -> Config {
        self.sink = Some(Arc::new(sink));
        self
    }
}

/// `$XDG_RUNTIME_DIR/ava-utils/`.
pub fn default_base_dir() -> io::Result<PathBuf> {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => Ok(PathBuf::from(dir).join("ava-utils")),
        _ => Err(io::Error::new(
            io::ErrorKind::NotFound,
            "XDG_RUNTIME_DIR is not set; set it or give a base_dir",
        )),
    }
}
