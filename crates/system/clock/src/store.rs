use super::{Error, Response, warn};
use crate::schedule::Entry;
use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

#[derive(Default, Serialize, Deserialize)]
pub(super) struct State {
    pub next_id: u64,
    pub schedules: BTreeMap<u64, Entry>,
    pub jobs: BTreeMap<String, Job>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Job {
    pub finished_ms: i64,
    pub reply: Response,
}

impl State {
    pub fn prune(&mut self, now: i64, retention: i64, ctx: &mut dyn Ctx<Response>) -> bool {
        let old_count = self.jobs.len();
        let cutoff = now.saturating_sub(retention);
        self.jobs.retain(|_, job| {
            ctx.progress();
            ctx.stopping() || job.finished_ms >= cutoff
        });
        self.jobs.len() != old_count
    }
}

pub(super) const STATE_FILE: &str = "state.json";

pub(super) struct Store {
    data: PathBuf,
    pub jobs: PathBuf,
}

impl Store {
    pub fn new(data: &Path) -> io::Result<Self> {
        let jobs = data.join("jobs");
        match fs::create_dir(&jobs) {
            Ok(()) => File::open(data)?.sync_all()?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        Ok(Self {
            data: data.into(),
            jobs,
        })
    }

    pub fn open_lock(&self, name: &str) -> io::Result<File> {
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.jobs.join(name))
    }

    pub fn lock(&self, ctx: &dyn Ctx<Response>) -> Result<File, Error> {
        let lock = self.open_lock(".lock")?;
        loop {
            match lock.try_lock() {
                Ok(()) => return Ok(lock),
                Err(TryLockError::WouldBlock) => {
                    if ctx.stopping() {
                        return Err(Error::Stopped);
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(TryLockError::Error(error)) => return Err(error.into()),
            }
        }
    }

    pub fn read(&self) -> Result<State, Error> {
        match fs::read(self.jobs.join(STATE_FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(Error::State),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(State::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn write(&self, state: &State) -> Result<(), Error> {
        // Publish schedule changes and their job replies in a single rename.
        // A retry can only see the old state or both parts of the completed job.
        let bytes = serde_json::to_vec(state).map_err(Error::State)?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = self.jobs.join(format!(
                ".{STATE_FILE}.tmp-{}-{sequence}",
                std::process::id()
            ));
            let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            };
            let result = (|| {
                file.write_all(&bytes)?;
                file.sync_all()?;
                drop(file);
                fs::rename(&path, self.jobs.join(STATE_FILE))?;
                File::open(&self.jobs)?.sync_all()
            })();
            if result.is_err() {
                let _ = fs::remove_file(path);
            }
            return Ok(result?);
        }
    }

    pub fn clean_temps(
        &self,
        warnings: &mut Vec<String>,
        ctx: &mut dyn Ctx<Response>,
    ) -> io::Result<()> {
        let now = SystemTime::now();
        for folder in [&self.data, &self.jobs] {
            for entry in fs::read_dir(folder)? {
                if ctx.stopping() {
                    return Ok(());
                }
                ctx.progress();
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        warn(
                            format!("Cannot read entry in {}: {error}", folder.display()),
                            warnings,
                            ctx,
                        );
                        continue;
                    }
                };
                let name = entry.file_name();
                let name = name.as_encoded_bytes();
                if !name.starts_with(b".")
                    || !name[1..].windows(5).enumerate().any(|(index, part)| {
                        index > 0 && part == b".tmp-" && index + 6 < name.len()
                    })
                {
                    continue;
                }
                let path = entry.path();
                let remove = || -> io::Result<bool> {
                    let metadata = fs::symlink_metadata(&path)?;
                    if metadata.is_file()
                        && now
                            .duration_since(metadata.modified()?)
                            .is_ok_and(|age| age > Duration::from_secs(3600))
                    {
                        fs::remove_file(&path)?;
                        return Ok(true);
                    }
                    Ok(false)
                };
                match remove() {
                    Ok(true) => ctx.log(
                        Level::Info,
                        &format!("Removed old temp file {}", path.display()),
                    ),
                    Ok(false) => {}
                    Err(error) => warn(
                        format!("Cannot clean {}: {error}", path.display()),
                        warnings,
                        ctx,
                    ),
                }
            }
        }
        Ok(())
    }
}
