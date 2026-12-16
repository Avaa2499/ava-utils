//! Record each reply before publishing the new calendar, then finish the job after a crash.

use super::*;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

pub(super) fn key(id: &str) -> String {
    format!("job-{:x}", Sha256::digest(id.as_bytes()))
}

fn is_key(name: &str) -> bool {
    name.strip_prefix("job-")
        .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

pub(super) fn is_temp(name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|name| name.split_once(".tmp-"))
        .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty())
}

pub(super) fn prune(
    folder: &Path,
    prefix: Option<&str>,
    retention: Option<Duration>,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Error> {
    let now = SystemTime::now();
    for entry in fs::read_dir(folder)? {
        check_stop(ctx)?;
        ctx.progress();
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let temp = is_temp(name) && prefix.is_none_or(|prefix| name.starts_with(prefix));
        let limit = if temp {
            Duration::from_secs(3600)
        } else if let Some(limit) = retention.filter(|_| is_key(name)) {
            limit
        } else {
            continue;
        };
        if entry.file_type()?.is_file()
            && now
                .duration_since(entry.metadata()?.modified()?)
                .is_ok_and(|age| age > limit)
        {
            fs::remove_file(entry.path())?;
            if temp {
                ctx.log(
                    Level::Info,
                    &format!("Removed old temp file {}", entry.path().display()),
                );
            }
        }
    }
    Ok(())
}

pub(super) fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, Error> {
    read_optional(path)?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(Error::Record))
        .transpose()
}

fn write<T: Serialize>(path: &Path, value: &T) -> Result<(), Error> {
    cards::write_atomic(path, &serde_json::to_vec(value).map_err(Error::Record)?)?;
    Ok(())
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Identity {
    Missing,
    File {
        dev: u64,
        ino: u64,
        size: u64,
        mtime: i128,
        ctime: i128,
    },
}

impl From<&fs::Metadata> for Identity {
    fn from(metadata: &fs::Metadata) -> Self {
        Self::File {
            dev: metadata.dev(),
            ino: metadata.ino(),
            size: metadata.size(),
            mtime: metadata.mtime() as i128 * 1_000_000_000 + metadata.mtime_nsec() as i128,
            ctime: metadata.ctime() as i128 * 1_000_000_000 + metadata.ctime_nsec() as i128,
        }
    }
}

impl Identity {
    pub(super) fn at(path: &Path) -> io::Result<Self> {
        match fs::symlink_metadata(path) {
            Ok(metadata) => Ok(Self::from(&metadata)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::Missing),
            Err(error) => Err(error),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Pending {
    pub key: String,
    pub target: PathBuf,
    pub stage: PathBuf,
    pub reply: Response,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<Identity>,
}

impl Pending {
    pub(super) fn finish(
        self,
        jobs: &Path,
        ctx: &mut dyn Ctx<Response>,
        recovering: bool,
    ) -> Result<Response, Error> {
        let parent = self
            .target
            .parent()
            .filter(|parent| {
                self.target.is_absolute()
                    && !parent.starts_with(jobs)
                    && self.stage.parent() == Some(parent)
            })
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid pending job folder")
            })?;
        let filename = self
            .target
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if filename.is_empty()
            || !is_key(&self.key)
            || !self
                .stage
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| is_temp(name) && name.starts_with(&format!(".{filename}.tmp-")))
        {
            return Err(
                io::Error::new(io::ErrorKind::InvalidData, "invalid pending job paths").into(),
            );
        }

        let record = jobs.join(&self.key);
        if let Some(reply) = read(&record)? {
            fs::remove_file(jobs.join(".pending"))?;
            sync_dir(jobs)?;
            return Ok(reply);
        }
        if !recovering
            && let Some(expected) = self.identity
            && Identity::at(&self.target)? != expected
        {
            fs::remove_file(&self.stage)?;
            fs::remove_file(jobs.join(".pending"))?;
            sync_dir(jobs)?;
            return Err(Error::Conflict(self.target.clone()));
        }
        match fs::rename(&self.stage, &self.target) {
            Ok(()) => {}
            // The synced stage disappears when the calendar is published.
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && !self.stage.try_exists()?
                    && self.target.is_file() => {}
            Err(error) => return Err(error.into()),
        }
        sync_dir(parent)?;
        write(&record, &self.reply)?;
        sync_dir(jobs)?;
        ctx.progress();
        ctx.log(Level::Info, "Saved task in the calendar");
        fs::remove_file(jobs.join(".pending"))?;
        sync_dir(jobs)?;
        Ok(self.reply)
    }
}

pub(super) fn recover(jobs: &Path, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
    if let Some(pending) = read::<Pending>(&jobs.join(".pending"))? {
        pending.finish(jobs, ctx, true)?;
    }
    Ok(())
}

pub(super) fn apply(
    jobs: &Path,
    key: String,
    target: &Path,
    bytes: &[u8],
    identity: Identity,
    reply: Response,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let filename = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid calendar file name"))?;
    let stage = target.with_file_name(format!(".{filename}.tmp-{}", cards::new_uid()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&stage)?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = result {
        let _ = fs::remove_file(&stage);
        return Err(error.into());
    }
    if let Some(parent) = stage.parent() {
        sync_dir(parent)?;
    }
    let pending = Pending {
        key,
        target: target.into(),
        stage,
        reply,
        identity: Some(identity),
    };
    write(&jobs.join(".pending"), &pending)?;
    sync_dir(jobs)?;
    pending.finish(jobs, ctx, false)
}
