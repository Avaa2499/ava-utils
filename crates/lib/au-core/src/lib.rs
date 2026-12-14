//! au-core: the helper library every crate runs on.
//!
//! A crate sees only [`Ctx`]. Its single door is
//! `pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error>`.

use std::path::Path;

mod adapter;
mod ctx;
pub mod frame;
mod limits;
mod link;
pub mod locks;
pub mod serve;
mod test_ctx;
pub use adapter::{CrateAdapter, command_help, command_is_permanent, manifest_listener};
pub use ctx::{RealCtx, append_log};
pub use limits::Limits;
pub use test_ctx::{LogLine, TestCtx};

/// How serious a log line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Yellow,
    Orange,
    Red,
}

/// Everything a crate may use from the outside world.
///
/// `R` is the crate's `Response` type, used by [`Ctx::emit`].
pub trait Ctx<R> {
    /// Report that the current job moved forward (a file, a chunk, a percent).
    /// "Still working" is only sent if this was called since the last one.
    fn progress(&mut self);

    /// A setting's value: the flow's value if the flow sets it, else `config.toml`,
    /// else `None` (the crate then uses the default from its manifest).
    fn setting(&self, name: &str) -> Option<String>;

    /// Write a line to this crate's own log.
    fn log(&mut self, level: Level, message: &str);

    /// This crate's own data folder. It exists when `run` is called.
    fn data_dir(&self) -> &Path;

    /// Send one result now, for crates whose manifest says `output = "over-time"`.
    fn emit(&mut self, result: R);

    /// This job's ID. It stays the same when the job is sent again after a crash, so a
    /// crate that changes something can tell a repeat from a new job.
    fn job_id(&self) -> &str;

    /// True once the crate is asked to stop (disable, upgrade, logout).
    /// A crate that runs for a long time checks this and returns.
    fn stopping(&self) -> bool;
}
