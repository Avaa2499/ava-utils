use crate::{Error, Response, check_stopping};
use au_core::{Ctx, Level};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

pub(super) struct Jobs {
    folder: PathBuf,
    _lock: File,
}

pub(super) fn key(id: &str) -> String {
    let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("job-{hex}")
}

impl Jobs {
    pub(super) fn open(data: &Path, ctx: &mut dyn Ctx<Response>) -> Result<Self, Error> {
        check_stopping(ctx)?;
        let folder = data.join("jobs");
        fs::create_dir_all(&folder)?;
        File::open(data)?.sync_all()?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(folder.join(".lock"))?;
        loop {
            check_stopping(ctx)?;
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(25)),
                Err(TryLockError::Error(error)) => return Err(error.into()),
            }
        }
        for dir in [data, &folder] {
            prune(dir, Duration::from_secs(3600), is_temp, ctx, true)?;
        }
        Ok(Self {
            folder,
            _lock: lock,
        })
    }

    pub(super) fn prune(&self, age: Duration, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
        prune(
            &self.folder,
            age,
            |name| {
                name.strip_prefix("job-").is_some_and(|hex| {
                    hex.len().is_multiple_of(2) && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            },
            ctx,
            false,
        )
    }

    pub(super) fn reply(&self, key: &str) -> Result<Option<Response>, Error> {
        match fs::read(self.folder.join(key)) {
            Ok(bytes) if bytes.is_empty() => Err(Error::InterruptedJob),
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) fn fetch(
        &self,
        key: &str,
        fetch: impl FnOnce() -> Result<Response, Error>,
    ) -> Result<Response, Error> {
        // An empty record marks a job that may have contacted the service.
        self.write(key, &[])?;
        match fetch() {
            Ok(reply) => {
                self.write(key, &serde_json::to_vec(&reply)?)?;
                Ok(reply)
            }
            Err(error) => {
                fs::remove_file(self.folder.join(key))?;
                Err(error)
            }
        }
    }

    fn write(&self, key: &str, bytes: &[u8]) -> Result<(), Error> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let (temp, mut file) = loop {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let temp = self
                .folder
                .join(format!(".{key}.tmp-{}-{sequence}", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&temp) {
                Ok(file) => break (temp, file),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        };
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, self.folder.join(key))
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(&temp);
            return Err(error.into());
        }
        File::open(&self.folder)?.sync_all()?;
        Ok(())
    }
}

fn is_temp(name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|name| name.split_once(".tmp-"))
        .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty())
}

fn prune(
    folder: &Path,
    age: Duration,
    matches: impl Fn(&str) -> bool,
    ctx: &mut dyn Ctx<Response>,
    log_removal: bool,
) -> Result<(), Error> {
    let now = SystemTime::now();
    for entry in fs::read_dir(folder)? {
        check_stopping(ctx)?;
        ctx.progress();
        let entry = entry?;
        let filename = entry.file_name();
        let Some(name) = filename.to_str().filter(|name| matches(name)) else {
            continue;
        };
        if entry.file_type()?.is_file()
            && now
                .duration_since(entry.metadata()?.modified()?)
                .is_ok_and(|elapsed| elapsed > age)
        {
            fs::remove_file(entry.path())?;
            if log_removal {
                ctx.log(Level::Info, &format!("Removed old temp file {name:?}"));
            }
        }
    }
    Ok(())
}
