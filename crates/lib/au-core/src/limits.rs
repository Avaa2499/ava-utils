//! The two general settings that decide how a result travels: `size_limit` and `disk_size`.

use std::fs;
use std::path::Path;

use crate::frame::DEFAULT_SIZE_LIMIT;

/// The most either setting may be: 4 GiB, what the 4-byte length allows.
pub const MAX_SETTING: usize = 4 * 1024 * 1024 * 1024;

/// The least `size_limit` may be: 1 KiB, so a hello and the control messages still fit.
pub const MIN_SIZE_LIMIT: usize = 1024;

/// The default disk size: 256 MiB.
pub const DEFAULT_DISK_SIZE: usize = 256 * 1024 * 1024;

/// Room above the disk size that a receiver allows a reassembled result, so a result just
/// under the disk size still fits with its wrapping.
pub const MARGIN: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Data up to this goes as bytes in one message; bigger goes in pieces of this size.
    pub size_limit: usize,
    /// A result in memory bigger than this is written to a file and sent as its path.
    pub disk_size: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            size_limit: DEFAULT_SIZE_LIMIT,
            disk_size: DEFAULT_DISK_SIZE,
        }
    }
}

impl Limits {
    /// Read `size_limit` and `disk_size` from the top level of `<install>/config.toml`.
    /// A missing file, key or a value under 1 means the default; a value over 4 GiB is 4 GiB.
    /// A `size_limit` under 1 KiB is 1 KiB.
    pub fn load(install: &Path) -> Self {
        let mut limits = Self::default();
        let Ok(text) = fs::read_to_string(install.join("config.toml")) else {
            return limits;
        };
        let Ok(table) = text.parse::<toml::Table>() else {
            return limits;
        };
        let setting = |key: &str| {
            let value = table.get(key)?.as_integer()?;
            (value >= 1).then(|| usize::try_from(value).map_or(MAX_SETTING, |v| v.min(MAX_SETTING)))
        };
        if let Some(value) = setting("size_limit") {
            limits.size_limit = value.max(MIN_SIZE_LIMIT);
        }
        if let Some(value) = setting("disk_size") {
            limits.disk_size = value;
        }
        limits
    }

    /// The most a receiver puts back together in memory.
    pub fn reassembly_max(&self) -> usize {
        self.disk_size.saturating_add(MARGIN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_overrides() {
        let dir = std::env::temp_dir().join(format!("au-limits-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(Limits::load(&dir), Limits::default());
        fs::write(
            dir.join("config.toml"),
            "size_limit = 1024\ndisk_size = 99999999999999\n[notes]\nsize_limit = 5\n",
        )
        .unwrap();
        let limits = Limits::load(&dir);
        assert_eq!(limits.size_limit, 1024);
        assert_eq!(limits.disk_size, MAX_SETTING);
        fs::write(dir.join("config.toml"), "size_limit = 0\n").unwrap();
        assert_eq!(Limits::load(&dir), Limits::default());
        fs::write(dir.join("config.toml"), "size_limit = 1\n").unwrap();
        assert_eq!(Limits::load(&dir).size_limit, MIN_SIZE_LIMIT);
        let _ = fs::remove_dir_all(&dir);
    }
}
