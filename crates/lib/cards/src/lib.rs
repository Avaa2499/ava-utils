//! The line format that iCalendar (RFC 5545, `.ics`) and vCard (RFC 6350, `.vcf`) share:
//! folding, content lines and parameters, TEXT escaping, structured values, durations,
//! BEGIN/END components, new UIDs and crash-safe file writes.
//!
//! Knows nothing about events, tasks or contacts; each crate keeps its own meaning on top.

mod atomic;
mod component;
mod duration;
mod line;
mod text;
mod uid;

pub use atomic::write_atomic;
pub use component::{Component, Problem, components};
pub use duration::parse_duration;
pub use line::{ContentLine, Logical, fold, parse_line, unfold};
pub use text::{escape, split_structured, unescape};
pub use uid::new_uid;
