//! PROTOTYPE of the helper library's talking part. See README.md.
//!
//! A [`Node`] is one crate's talking part. It makes the crate's socket file,
//! says hello to the crates it uses and to the crates that use it, pushes
//! output to the crates that use it, keeps every message until the receiver
//! says "done", and raises warnings when "still working" is missed.

mod config;
mod node;
pub mod wire;

pub use config::{Config, Event, Level, Side, Sink, Timings, default_base_dir};
pub use node::{Incoming, Node, socket_path};
