//! Retain replies for playback jobs and mark sessions that may have started.

use crate::{Error, Response};
use au_core::{Ctx, Level};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

pub(super) struct PlaybackLock(File);

impl Drop for PlaybackLock {
    fn drop(&mut self) {
        // Release the lock even if a concurrent fork briefly inherited the file.
        let _ = self.0.unlock();
    }
}

pub(super) fn lock(jobs: &Path) -> Result<PlaybackLock, Error> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(jobs.join(".lock"))?;
    lock.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => Error::Busy,
        TryLockError::Error(error) => Error::Io(error),
    })?;
    Ok(PlaybackLock(lock))
}

pub(super) fn key(id: &str) -> String {
    let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("job-{hex}")
}

pub(super) fn reply(path: &Path) -> Result<Option<Result<Response, String>>, Error> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(Error::Record),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn save(path: &Path, reply: &Result<Response, String>) -> Result<(), Error> {
    let bytes = serde_json::to_vec(reply).map_err(Error::Record)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let temp = path.with_file_name(format!(
        ".{}.tmp-{}",
        name.to_string_lossy(),
        std::process::id()
    ));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    let result = (|| {
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        if let Some(folder) = path.parent() {
            File::open(folder)?.sync_all()?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub(super) fn prune(
    data: &Path,
    jobs: &Path,
    retention: Duration,
    ctx: &mut dyn Ctx<Response>,
) -> io::Result<()> {
    for folder in [data, jobs] {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            ctx.progress();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let temp = name.starts_with('.') && name.contains(".tmp-");
            let record = folder == jobs
                && name.strip_prefix("job-").is_some_and(|hex| {
                    hex.len().is_multiple_of(2) && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
                });
            if !(temp || record) || !entry.file_type()?.is_file() {
                continue;
            }
            let age = entry.metadata()?.modified()?.elapsed().unwrap_or_default();
            if (temp && age > Duration::from_secs(3_600)) || (record && age > retention) {
                fs::remove_file(entry.path())?;
                if temp {
                    ctx.log(Level::Info, &format!("Removed old temp file {name:?}"));
                }
            }
        }
    }
    Ok(())
}
