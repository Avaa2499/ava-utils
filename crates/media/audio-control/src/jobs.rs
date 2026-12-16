use super::{Error, Response, check_stopping};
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

impl Jobs {
    pub(super) fn open(ctx: &mut dyn Ctx<Response>, retention: Duration) -> Result<Self, Error> {
        let data = ctx.data_dir().to_path_buf();
        let folder = data.join("jobs");
        fs::create_dir_all(&folder)?;
        File::open(&data)?.sync_all()?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(folder.join(".lock"))?;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) => {
                    check_stopping(ctx)?;
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(TryLockError::Error(error)) => return Err(error.into()),
            }
        }
        prune(&data, None, ctx)?;
        prune(&folder, Some(retention), ctx)?;
        Ok(Self {
            folder,
            _lock: lock,
        })
    }

    pub(super) fn record(&self, id: &str) -> Record<'_> {
        let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
        Record {
            jobs: self,
            name: format!("job-{hex}"),
        }
    }
}

pub(super) struct Record<'a> {
    jobs: &'a Jobs,
    name: String,
}

impl Record<'_> {
    /// The reply stored when this job finished, if it did.
    pub(super) fn load(&self) -> Result<Option<Response>, Error> {
        match fs::read(self.jobs.folder.join(&self.name)) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| Error::InvalidRecord),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) fn store(&self, reply: &Response) -> Result<(), Error> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let bytes = serde_json::to_vec(reply).map_err(|_| Error::InvalidRecord)?;
        let folder = &self.jobs.folder;
        let (temp, mut file) = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let temp = folder.join(format!(".{}.tmp-{}-{id}", self.name, std::process::id()));
            match OpenOptions::new().create_new(true).write(true).open(&temp) {
                Ok(file) => break (temp, file),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        };
        let result = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            fs::rename(&temp, folder.join(&self.name))?;
            File::open(folder)?.sync_all()
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        Ok(result?)
    }
}

fn prune(
    folder: &Path,
    retention: Option<Duration>,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Error> {
    let now = SystemTime::now();
    check_stopping(ctx)?;
    for entry in fs::read_dir(folder)? {
        check_stopping(ctx)?;
        let entry = entry?;
        ctx.progress();
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let temp = name
            .strip_prefix('.')
            .and_then(|name| name.split_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
        let job = name.strip_prefix("job-").is_some_and(|hex| {
            hex.len().is_multiple_of(2) && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
        });
        let limit = if temp {
            Duration::from_secs(3_600)
        } else if let Some(limit) = retention.filter(|_| job) {
            limit
        } else {
            continue;
        };
        if now
            .duration_since(entry.metadata()?.modified()?)
            .is_ok_and(|age| age > limit)
        {
            fs::remove_file(entry.path())?;
            if temp {
                ctx.log(Level::Info, &format!("Removed old temp file {name:?}"));
            }
        }
    }
    Ok(())
}
