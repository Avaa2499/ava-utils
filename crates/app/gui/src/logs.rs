//! Reading every crate's log, merged by time. Log files are plain text that anyone may read;
//! only the crate writes its own.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// How much of the end of each log file is read: enough for the newest lines.
const TAIL: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// `2026-12-03 09:41:07.123` (older lines stop at seconds)
    pub time: String,
    /// info, yellow, orange or red
    pub level: String,
    pub name: String,
    pub message: String,
}

impl Line {
    /// `2026-12-03 09:41:07 yellow media-converter: no progress for 11 s on message 42`
    fn parse(text: &str) -> Option<Self> {
        let (date, rest) = text.split_once(' ')?;
        let (clock, rest) = rest.split_once(' ')?;
        let (level, rest) = rest.split_once(' ')?;
        let (name, message) = rest.split_once(": ")?;
        let valid_clock = clock.len() == 8
            || matches!(
                clock.as_bytes().get(8..),
                Some([b'.', b'0'..=b'9', b'0'..=b'9', b'0'..=b'9'])
            );
        if date.len() != 10 || !valid_clock {
            return None;
        }
        Some(Self {
            time: format!("{date} {clock}"),
            level: level.to_string(),
            name: name.to_string(),
            message: message.to_string(),
        })
    }

    /// 0 info, 1 yellow, 2 orange, 3 red.
    pub fn rank(&self) -> i32 {
        match self.level.as_str() {
            "yellow" => 1,
            "orange" => 2,
            "red" => 3,
            _ => 0,
        }
    }
}

/// Remembers each file's lines until the file changes, so following the logs live only reads
/// what changed.
#[derive(Default)]
pub struct Reader {
    seen: HashMap<PathBuf, (u64, Option<SystemTime>, Vec<Line>)>,
}

impl Reader {
    /// The newest `limit` lines of the named crates' current log files, oldest first.
    pub fn newest(&mut self, install: &Path, names: &[String], limit: usize) -> Vec<Line> {
        let mut all = Vec::new();
        for name in names {
            let path = install.join(name).join("logs").join(format!("{name}.log"));
            let Ok(meta) = std::fs::metadata(&path) else {
                self.seen.remove(&path);
                continue;
            };
            let stamp = (meta.len(), meta.modified().ok());
            match self.seen.get(&path) {
                Some((len, modified, lines)) if (*len, *modified) == stamp => {
                    all.extend(lines.iter().cloned());
                }
                _ => {
                    let lines = tail(&path, meta.len());
                    all.extend(lines.iter().cloned());
                    self.seen.insert(path, (stamp.0, stamp.1, lines));
                }
            }
        }
        // The time text sorts as the time does; a stable sort keeps each file's own order.
        all.sort_by(|a, b| a.time.cmp(&b.time));
        let skip = all.len().saturating_sub(limit);
        all.split_off(skip)
    }
}

fn tail(path: &Path, len: u64) -> Vec<Line> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let start = len.saturating_sub(TAIL);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.lines();
    if start > 0 {
        // The first line was cut in the middle.
        lines.next();
    }
    lines.filter_map(Line::parse).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("au-gui-logs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(install: &Path, name: &str, text: &str) {
        let logs = install.join(name).join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join(format!("{name}.log")), text).unwrap();
    }

    #[test]
    fn parses_a_line() {
        let line =
            Line::parse("2026-12-03 09:41:07 yellow media-converter: no progress: 11 s").unwrap();
        assert_eq!(line.time, "2026-12-03 09:41:07");
        assert_eq!(line.level, "yellow");
        assert_eq!(line.name, "media-converter");
        assert_eq!(line.message, "no progress: 11 s");
        assert_eq!(line.rank(), 1);
        assert!(Line::parse("not a log line").is_none());
    }

    #[test]
    fn merges_crates_by_time_and_keeps_the_newest() {
        let install = scratch("merge");
        write(
            &install,
            "a",
            "2026-12-03 09:00:01 info a: one\n2026-12-03 09:00:01.230 red a: three\n",
        );
        write(
            &install,
            "b",
            "2026-12-03 09:00:01.023 info b: two\nbroken\n",
        );
        let names = ["a", "b", "missing"].map(String::from);
        let mut reader = Reader::default();
        let lines = reader.newest(&install, &names, 10);
        let messages: Vec<&str> = lines.iter().map(|l| l.message.as_str()).collect();
        assert_eq!(messages, ["one", "two", "three"]);
        assert_eq!(lines[1].time, "2026-12-03 09:00:01.023");
        let newest = reader.newest(&install, &names, 2);
        assert_eq!(newest.len(), 2);
        assert_eq!(newest[1].message, "three");

        std::fs::write(
            install.join("b/logs/b.log"),
            "2026-12-03 09:00:02 info b: two\n2026-12-03 09:00:04 orange b: four\n",
        )
        .unwrap();
        let lines = reader.newest(&install, &names, 10);
        assert_eq!(lines.last().unwrap().message, "four");
    }

    #[test]
    fn a_big_file_is_read_from_its_end() {
        let install = scratch("big");
        let mut text = String::new();
        let mut n = 0;
        while text.len() < 3 * TAIL as usize {
            text.push_str(&format!("2026-12-03 09:00:00 info a: line {n}\n"));
            n += 1;
        }
        write(&install, "a", &text);
        let lines = Reader::default().newest(&install, &["a".to_string()], usize::MAX);
        assert_eq!(lines.last().unwrap().message, format!("line {}", n - 1));
        assert!(lines.len() < n / 2);
        assert!(lines.iter().all(|l| l.message.starts_with("line ")));
    }
}
