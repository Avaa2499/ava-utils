use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::{Builder, NamedTempFile};

use crate::{Error, Response, check_stop};

pub(super) struct Jobs {
    dir: PathBuf,
    output: PathBuf,
    key: String,
    _lock: File,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    key: String,
    response: Response,
    device: u64,
    inode: u64,
}

impl Jobs {
    pub(super) fn open(
        ctx: &mut dyn Ctx<Response>,
        retention: Duration,
        input: &Path,
    ) -> Result<Self, Error> {
        let data = ctx.data_dir().canonicalize()?;
        let dir = data.join("jobs");
        let output = data.join("output");
        fs::create_dir_all(&dir)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(".lock"))?;
        loop {
            check_stop(ctx)?;
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(TryLockError::Error(error)) => return Err(error.into()),
            }
        }
        fs::create_dir_all(&output)?;
        sync_dir(&data)?;

        let jobs = Self {
            dir,
            output,
            key: format!("job-{:x}", Sha256::digest(ctx.job_id().as_bytes())),
            _lock: lock,
        };
        jobs.recover(ctx)?;
        let protected = jobs.failed_temps()?;
        let input = input.canonicalize().ok();
        for folder in [&data, &jobs.dir, &jobs.output] {
            prune(
                folder,
                Duration::from_secs(3600),
                is_temp,
                input.as_deref(),
                &protected,
                ctx,
            )?;
        }
        prune(&jobs.dir, retention, is_reply, None, &[], ctx)?;
        Ok(jobs)
    }

    pub(super) fn reply(&self) -> Result<Option<Response>, Error> {
        read_record(&self.dir.join(&self.key))
    }

    pub(super) fn stage(&self, extension: &str) -> Result<(Response, NamedTempFile), Error> {
        for number in 0..10_000u64 {
            let name = format!("{}-{number}.{extension}", self.key);
            let file = self.output.join(&name);
            match fs::symlink_metadata(&file) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let staged = Builder::new()
                        .prefix(&format!(".{name}.tmp-"))
                        .tempfile_in(&self.output)?;
                    return Ok((Response { file }, staged));
                }
                Err(error) => return Err(error.into()),
                Ok(_) => continue,
            }
        }
        Err(io::Error::other("no free output name").into())
    }

    pub(super) fn publish(&self, response: &Response, staged: NamedTempFile) -> Result<(), Error> {
        staged.as_file().sync_all()?;
        let metadata = staged.as_file().metadata()?;
        let pending = Pending {
            key: self.key.clone(),
            response: Response {
                file: response.file.clone(),
            },
            device: metadata.dev(),
            inode: metadata.ino(),
        };
        // The journal survives a crash between publishing the file and saving the reply.
        write_record(&self.dir.join(".pending"), &pending)?;
        staged
            .persist_noclobber(&response.file)
            .map_err(|error| error.error)?;
        sync_dir(&self.output)?;
        self.finish(&pending)
    }

    fn recover(&self, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
        let path = self.dir.join(".pending");
        let pending = match read_record::<Pending>(&path) {
            Ok(Some(pending)) => pending,
            Ok(None) => return Ok(()),
            Err(error @ Error::InvalidRecord(_)) => return self.quarantine(ctx, &error),
            Err(error) => return Err(error),
        };
        if !is_reply(&pending.key) || pending.response.file.parent() != Some(&self.output) {
            return self.quarantine(ctx, &invalid_pending());
        }
        match fs::symlink_metadata(&pending.response.file) {
            Ok(metadata)
                if metadata.is_file()
                    && metadata.dev() == pending.device
                    && metadata.ino() == pending.inode =>
            {
                sync_dir(&self.output)?;
                match self.finish(&pending) {
                    Ok(()) => Ok(()),
                    Err(error @ Error::InvalidRecord(_)) => self.quarantine(ctx, &error),
                    Err(error) => Err(error),
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::remove_file(path)?;
                Ok(sync_dir(&self.dir)?)
            }
            Err(error) => Err(error.into()),
            Ok(_) => self.quarantine(ctx, &invalid_pending()),
        }
    }

    fn quarantine(&self, ctx: &mut dyn Ctx<Response>, error: &Error) -> Result<(), Error> {
        ctx.log(
            Level::Red,
            &format!("Cannot finish the pending encrypter job: {error}"),
        );
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let base = format!(".pending.failed-{millis}");
        let mut name = base.clone();
        let mut suffix = 2;
        while fs::symlink_metadata(self.dir.join(&name)).is_ok() {
            name = format!("{base}-{suffix}");
            suffix += 1;
        }
        fs::rename(self.dir.join(".pending"), self.dir.join(name))?;
        Ok(sync_dir(&self.dir)?)
    }

    fn failed_temps(&self) -> io::Result<Vec<(u64, u64)>> {
        let mut ids = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            if !entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(".pending.failed-"))
                || !entry.file_type()?.is_file()
            {
                continue;
            }
            let bytes = match fs::read(entry.path()) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if let Ok(pending) = serde_json::from_slice::<Pending>(&bytes) {
                ids.push((pending.device, pending.inode));
            }
        }
        Ok(ids)
    }

    fn finish(&self, pending: &Pending) -> Result<(), Error> {
        write_record(&self.dir.join(&pending.key), &pending.response)?;
        fs::remove_file(self.dir.join(".pending"))?;
        Ok(sync_dir(&self.dir)?)
    }
}

fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

fn invalid_pending() -> Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid pending output").into()
}

fn read_record<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, Error> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(Error::InvalidRecord),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn write_record(path: &Path, record: &impl Serialize) -> Result<(), Error> {
    let (Some(dir), Some(name)) = (
        path.parent(),
        path.file_name().and_then(|name| name.to_str()),
    ) else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid record path").into());
    };
    let bytes = serde_json::to_vec(record).map_err(Error::InvalidRecord)?;
    let mut staged = Builder::new()
        .prefix(&format!(".{name}.tmp-"))
        .tempfile_in(dir)?;
    staged.write_all(&bytes)?;
    staged.as_file().sync_all()?;
    staged.persist(path).map_err(|error| error.error)?;
    Ok(sync_dir(dir)?)
}

fn is_reply(name: &str) -> bool {
    name.strip_prefix("job-")
        .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn is_temp(name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|name| name.split_once(".tmp-"))
        .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty())
}

fn prune(
    folder: &Path,
    age: Duration,
    matches: fn(&str) -> bool,
    input: Option<&Path>,
    protected: &[(u64, u64)],
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Error> {
    let now = SystemTime::now();
    for entry in fs::read_dir(folder)? {
        check_stop(ctx)?;
        let entry = entry?;
        ctx.progress();
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|name| matches(name)) else {
            continue;
        };
        let metadata = entry.metadata()?;
        if !entry.file_type()?.is_file()
            || input == Some(entry.path().as_path())
            || protected.contains(&(metadata.dev(), metadata.ino()))
        {
            continue;
        }
        if now
            .duration_since(metadata.modified()?)
            .is_ok_and(|elapsed| elapsed > age)
        {
            fs::remove_file(entry.path())?;
            if is_temp(name) {
                ctx.log(Level::Info, &format!("Removed old temp file {name:?}"));
            }
        }
    }
    Ok(())
}
