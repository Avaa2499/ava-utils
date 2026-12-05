use super::{Error, Response};
use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

#[derive(Serialize, Deserialize)]
struct Record {
    name: String,
    done: bool,
}

pub fn key(id: &str) -> String {
    format!("job-{:x}", Sha256::digest(id.as_bytes()))
}

pub fn replay(record: &Path, data: &Path) -> Result<Option<Response>, Error> {
    let bytes = match fs::read(record) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let Record { name, done } = serde_json::from_slice(&bytes).map_err(|_| Error::InvalidRecord)?;
    let key = record
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(Error::InvalidRecord)?;
    let valid = name
        .strip_prefix("capture-")
        .and_then(|name| name.strip_prefix(key))
        .and_then(|name| name.strip_prefix('-'))
        .and_then(|name| {
            name.strip_suffix(".jpg")
                .or_else(|| name.strip_suffix(".mp4"))
        })
        .and_then(|name| name.split_once('-'))
        .is_some_and(|(time, sequence)| {
            time.parse::<u64>().is_ok() && sequence.parse::<u64>().is_ok()
        });
    if !valid {
        return Err(Error::InvalidRecord);
    }
    let path = data.join(&name);
    if !done {
        // Publication is the commit point. A capture with no published file may
        // have used the camera before the crash and must not start again.
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() && metadata.len() > 0 => {
                File::open(data)?.sync_all()?;
                store(record, &name, true)?;
            }
            Ok(_) => return Err(Error::InvalidRecord),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(Error::Interrupted);
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(Some(Response { path }))
}

pub fn store(target: &Path, name: &str, done: bool) -> Result<(), Error> {
    let mut temp = Temp::new(target)?;
    serde_json::to_writer(
        &mut temp.file,
        &Record {
            name: name.into(),
            done,
        },
    )
    .map_err(io::Error::other)?;
    temp.file.flush()?;
    temp.file.sync_all()?;
    temp.publish(target)?;
    Ok(())
}

pub fn prune(
    folder: &Path,
    retention: Option<Duration>,
    ctx: &mut dyn Ctx<Response>,
) -> io::Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(folder)? {
        ctx.progress();
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let temp = name
            .strip_prefix('.')
            .and_then(|rest| rest.split_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
        let age = if temp {
            Duration::from_secs(3_600)
        } else if let Some(retention) = retention.filter(|_| {
            name.strip_prefix("job-").is_some_and(|key| {
                key.len() == 64 && key.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        }) {
            retention
        } else {
            continue;
        };
        if entry.file_type()?.is_file()
            && now
                .duration_since(entry.metadata()?.modified()?)
                .is_ok_and(|elapsed| elapsed > age)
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

pub struct Temp {
    pub path: PathBuf,
    pub file: File,
}

impl Temp {
    pub fn new(target: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = target
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "invalid temporary file name")
            })?;
        loop {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                target.with_file_name(format!(".{name}.tmp-{}-{sequence}", std::process::id()));
            match File::options()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(file) => return Ok(Self { path, file }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    pub fn publish(&self, target: &Path) -> io::Result<()> {
        let folder = target
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "target has no parent"))?;
        fs::rename(&self.path, target)?;
        File::open(folder)?.sync_all()
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
