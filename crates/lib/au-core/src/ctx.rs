//! The real [`Ctx`]: what a crate sees when it runs as part of the program.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::link::JobLink;
use crate::{Ctx, Level};

fn level_name(level: Level) -> &'static str {
    match level {
        Level::Info => "info",
        Level::Yellow => "yellow",
        Level::Orange => "orange",
        Level::Red => "red",
    }
}

/// The size at which the current log file is closed and a new one started.
pub const LOG_PIECE_SIZE: u64 = 1024 * 1024;

/// How many older pieces (`.1` newest to `.14` oldest) are kept next to the current file.
pub const LOG_OLDER_PIECES: u32 = 14;

static LOG_WRITE: Mutex<()> = Mutex::new(());

/// Append `YYYY-MM-DD HH:MM:SS.mmm level crate: message` to `<crate folder>/logs/<crate>.log`.
/// A full file (1 MiB) is renamed to `.log.1`, older pieces move up, `.log.14` is dropped.
/// A failure to log is returned, never raised.
pub fn append_log(crate_dir: &Path, name: &str, level: Level, message: &str) -> io::Result<()> {
    append_log_with(
        crate_dir,
        name,
        level,
        message,
        LOG_PIECE_SIZE,
        LOG_OLDER_PIECES,
    )
}

fn append_log_with(
    crate_dir: &Path,
    name: &str,
    level: Level,
    message: &str,
    piece_size: u64,
    older: u32,
) -> io::Result<()> {
    let logs = crate_dir.join("logs");
    fs::create_dir_all(&logs)?;
    let time = jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S%.3f");
    let line = format!("{time} {} {name}: {message}\n", level_name(level));
    let _guard = LOG_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let current = logs.join(format!("{name}.log"));
    let size = fs::metadata(&current).map_or(0, |m| m.len());
    if size > 0 && size + line.len() as u64 > piece_size {
        rotate(&logs, name, older)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(current)?;
    file.write_all(line.as_bytes())
}

fn rotate(logs: &Path, name: &str, older: u32) -> io::Result<()> {
    let piece = |n: u32| logs.join(format!("{name}.log.{n}"));
    match fs::remove_file(piece(older)) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    for n in (1..older).rev() {
        match fs::rename(piece(n), piece(n + 1)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    fs::rename(logs.join(format!("{name}.log")), piece(1))
}

/// Read the `[name]` section of `<install>/config.toml`. A missing file is no settings.
fn load_settings(install: &Path, name: &str) -> Result<HashMap<String, String>, String> {
    let path = install.join("config.toml");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(error) => return Err(format!("read {}: {error}", path.display())),
    };
    let table: toml::Table = text
        .parse()
        .map_err(|error| format!("parse {}: {error}", path.display()))?;
    let mut settings = HashMap::new();
    if let Some(toml::Value::Table(section)) = table.get(name) {
        for (key, value) in section {
            let text = match value {
                toml::Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            settings.insert(key.clone(), text);
        }
    }
    Ok(settings)
}

/// The [`Ctx`] of one job, running inside the program.
pub struct RealCtx {
    name: String,
    crate_dir: PathBuf,
    settings: HashMap<String, String>,
    job_id: String,
    progress_calls: usize,
    link: Option<Arc<JobLink>>,
}

impl RealCtx {
    /// A context for a job of crate `name`. Creates the crate folder.
    pub fn new(install: &Path, name: &str, job_id: &str) -> io::Result<Self> {
        let crate_dir = install.join(name);
        fs::create_dir_all(&crate_dir)?;
        let mut ctx = Self {
            name: name.to_string(),
            crate_dir,
            settings: HashMap::new(),
            job_id: job_id.to_string(),
            progress_calls: 0,
            link: None,
        };
        match load_settings(install, name) {
            Ok(settings) => ctx.settings = settings,
            Err(error) => ctx.write_log(Level::Red, &format!("config.toml ignored: {error}")),
        }
        Ok(ctx)
    }

    /// A context whose results, progress and stop flag go over a connection.
    pub(crate) fn linked(
        install: &Path,
        name: &str,
        job_id: &str,
        link: Arc<JobLink>,
    ) -> io::Result<Self> {
        let mut ctx = Self::new(install, name, job_id)?;
        ctx.link = Some(link);
        Ok(ctx)
    }

    /// How many times the crate reported progress.
    pub fn progress_calls(&self) -> usize {
        self.progress_calls
    }

    fn write_log(&self, level: Level, message: &str) {
        let _ = append_log(&self.crate_dir, &self.name, level, message);
    }
}

impl<R: Serialize> Ctx<R> for RealCtx {
    fn progress(&mut self) {
        self.progress_calls += 1;
        if let Some(link) = &self.link {
            link.progress();
        }
    }

    fn setting(&self, name: &str) -> Option<String> {
        self.settings.get(name).cloned()
    }

    fn log(&mut self, level: Level, message: &str) {
        self.write_log(level, message);
    }

    fn data_dir(&self) -> &Path {
        &self.crate_dir
    }

    fn emit(&mut self, result: R) {
        let Some(link) = &self.link else {
            self.write_log(Level::Yellow, "emit: no connection, result dropped");
            return;
        };
        match serde_json::to_value(&result) {
            Ok(value) => link.emit(value),
            Err(error) => self.write_log(Level::Yellow, &format!("emit: result dropped: {error}")),
        }
    }

    fn job_id(&self) -> &str {
        &self.job_id
    }

    fn stopping(&self) -> bool {
        self.link.as_ref().is_some_and(|link| link.stopping())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn scratch(name: &str) -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "au-ctx-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn no_config_means_no_settings() {
        let dir = scratch("none");
        let ctx = RealCtx::new(&dir, "notes", "j1").unwrap();
        assert_eq!(Ctx::<()>::setting(&ctx, "folder"), None);
        assert_eq!(Ctx::<()>::job_id(&ctx), "j1");
        assert!(!Ctx::<()>::stopping(&ctx));
        assert!(Ctx::<()>::data_dir(&ctx).ends_with("notes"));
    }

    #[test]
    fn settings_come_from_the_crate_section() {
        let dir = scratch("cfg");
        fs::write(
            dir.join("config.toml"),
            "name = \"au\"\n[notes]\nfolder = \"mine\"\njob_memory_days = 3\n[other]\nfolder = \"x\"\n",
        )
        .unwrap();
        let ctx = RealCtx::new(&dir, "notes", "j1").unwrap();
        assert_eq!(Ctx::<()>::setting(&ctx, "folder").as_deref(), Some("mine"));
        assert_eq!(
            Ctx::<()>::setting(&ctx, "job_memory_days").as_deref(),
            Some("3")
        );
        assert_eq!(Ctx::<()>::setting(&ctx, "name"), None);
    }

    #[test]
    fn log_line_format_and_emit_warning() {
        let dir = scratch("log");
        let mut ctx = RealCtx::new(&dir, "notes", "j1").unwrap();
        Ctx::<u8>::log(&mut ctx, Level::Orange, "hello");
        Ctx::<u8>::emit(&mut ctx, 1);
        Ctx::<u8>::progress(&mut ctx);
        assert_eq!(ctx.progress_calls(), 1);
        let text = fs::read_to_string(dir.join("notes/logs/notes.log")).unwrap();
        let mut lines = text.lines();
        let first = lines.next().unwrap();
        // "2026-12-03 09:41:07.123 orange notes: hello"
        let (time, rest) = first.split_at(23);
        assert_eq!(&time[19..20], ".");
        assert!(time[20..].bytes().all(|byte| byte.is_ascii_digit()));
        assert_eq!(&time[4..5], "-");
        assert_eq!(&time[13..14], ":");
        assert_eq!(rest, " orange notes: hello");
        assert!(lines.next().unwrap().contains("yellow notes: emit"));
    }

    fn count_files(dir: &Path) -> usize {
        fs::read_dir(dir.join("notes/logs")).unwrap().count()
    }

    #[test]
    fn log_rotates_past_the_piece_size() {
        let dir = scratch("rot");
        let crate_dir = dir.join("notes");
        for n in 0..200 {
            append_log_with(
                &crate_dir,
                "notes",
                Level::Info,
                &format!("line {n}"),
                500,
                14,
            )
            .unwrap();
        }
        let logs = crate_dir.join("logs");
        assert!(logs.join("notes.log.1").exists());
        assert!(count_files(&dir) <= 15);
        assert_eq!(count_files(&dir), 15);
        assert!(!logs.join("notes.log.15").exists());
        let current = fs::read_to_string(logs.join("notes.log")).unwrap();
        assert!(current.contains("line 199"));
        assert!(current.len() <= 500);
        let newest_old = fs::read_to_string(logs.join("notes.log.1")).unwrap();
        let first_current: usize = current
            .lines()
            .next()
            .unwrap()
            .rsplit(' ')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let last_old: usize = newest_old
            .lines()
            .last()
            .unwrap()
            .rsplit(' ')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(last_old + 1, first_current);
    }

    #[test]
    fn real_piece_size_is_one_mib() {
        let dir = scratch("mib");
        let crate_dir = dir.join("notes");
        let text = "x".repeat(1000);
        for _ in 0..1100 {
            append_log(&crate_dir, "notes", Level::Info, &text).unwrap();
        }
        let logs = crate_dir.join("logs");
        assert!(logs.join("notes.log.1").exists());
        assert!(!logs.join("notes.log.2").exists());
        assert!(fs::metadata(logs.join("notes.log")).unwrap().len() <= LOG_PIECE_SIZE);
    }

    #[test]
    fn broken_config_is_logged_not_fatal() {
        let dir = scratch("bad");
        fs::write(dir.join("config.toml"), "[[[").unwrap();
        let ctx = RealCtx::new(&dir, "notes", "j1").unwrap();
        assert_eq!(Ctx::<()>::setting(&ctx, "folder"), None);
        let text = fs::read_to_string(dir.join("notes/logs/notes.log")).unwrap();
        assert!(text.contains("red notes: config.toml ignored"));
    }
}
