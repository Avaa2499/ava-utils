//! PROTOTYPE of the helper library's talking part. See README.md.

mod config;
pub mod wire;

pub use config::{Config, Event, Level, Side, Sink, Timings, default_base_dir};
