use super::*;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const PART_PREFIX: &str = ".download.tmp-part-";
const VALIDATOR_PREFIX: &str = ".download-validator-";

pub(super) fn part_path(folder: &Path, hash: &str) -> PathBuf {
    folder.join(format!("{PART_PREFIX}{hash}"))
}

pub(super) fn validator_path(part: &Path) -> PathBuf {
    let hash = part
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix(PART_PREFIX))
        .unwrap_or_default();
    part.with_file_name(format!("{VALIDATOR_PREFIX}{hash}"))
}

pub(super) fn job_key(id: &str) -> String {
    format!("job-{}", fingerprint(id))
}

fn keyed(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|key| key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn lock(jobs: &Path, ctx: &dyn Ctx<Response>) -> Result<File, Error> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(jobs.join(".lock"))?;
    loop {
        check_stop(ctx)?;
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(100)),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

pub(super) fn destination(folder: &Path, uri: &Uri) -> io::Result<PathBuf> {
    let segment = uri.path().rsplit('/').next().unwrap_or_default();
    let clean: String = segment
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(180)
        .collect();
    let clean = clean.trim_matches('.');
    let name = if clean.is_empty() { "download" } else { clean };
    let (stem, extension) = name
        .rsplit_once('.')
        .map_or((name, String::new()), |(stem, extension)| {
            (stem, format!(".{extension}"))
        });
    // DOS device names are reserved even when an extension is present.
    let first = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved = matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            first
                .strip_prefix(prefix)
                .is_some_and(|tail| tail.len() == 1 && tail.as_bytes()[0].is_ascii_digit())
        });
    let stem = if reserved {
        format!("_{stem}")
    } else {
        stem.into()
    };
    let mut path = folder.join(format!("{stem}{extension}"));
    for suffix in 1u64.. {
        if !path_exists(&path)? {
            return Ok(path);
        }
        path = folder.join(format!("{stem}-{suffix}{extension}"));
    }
    Err(io::Error::other("no free download filename"))
}

fn path_exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) fn regular_file(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(Some(metadata)),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular file",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn read_record<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, Error> {
    if regular_file(path)?.is_none() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_slice(&fs::read(path)?)?))
}

pub(super) fn write_record(path: &Path, value: &impl Serialize) -> Result<(), Error> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let bytes = serde_json::to_vec(value)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::other("invalid record filename"))?;
    loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = path.with_file_name(format!(".{name}.tmp-{}-{id}", std::process::id()));
        let mut file = match File::create_new(&temp) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            result => result?,
        };
        let result = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        return result.map_err(Error::from);
    }
}

pub(super) fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(unix)]
pub(super) fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(not(unix))]
pub(super) fn sync_dir(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct Identity {
    size: u64,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

impl From<&fs::Metadata> for Identity {
    fn from(metadata: &fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            size: metadata.len(),
            #[cfg(unix)]
            device: metadata.dev(),
            #[cfg(unix)]
            inode: metadata.ino(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Pending {
    key: String,
    #[cfg_attr(unix, serde(with = "native_path"))]
    part: PathBuf,
    identity: Identity,
    response: Response,
}

impl Pending {
    fn finish(mut self, jobs: &Path, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
        let path = &self.response.path;
        let folder = path
            .parent()
            .filter(|path| path.is_absolute())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid download destination")
            })?;
        if !keyed(&self.key, "job-")
            || self.part.parent() != Some(folder)
            || !self
                .part
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| keyed(name, PART_PREFIX))
            || path == &self.part
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid pending download record",
            )
            .into());
        }
        let reply = jobs.join(&self.key);
        if let Some(response) = read_record(&reply)? {
            remove(&jobs.join(".pending"))?;
            sync_dir(jobs)?;
            return Ok(response);
        }
        match regular_file(&self.part)? {
            Some(metadata) if Identity::from(&metadata) == self.identity && !path_exists(path)? => {
                fs::rename(&self.part, path)?;
            }
            None if regular_file(path)?
                .is_some_and(|metadata| Identity::from(&metadata) == self.identity) => {}
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "staged download changed before publication",
                )
                .into());
            }
        }
        let validator = validator_path(&self.part);
        if let Err(error) = remove(&validator) {
            warn(ctx, &mut self.response.warnings, &validator, &error);
        }
        sync_dir(folder)?;
        write_record(&reply, &self.response)?;
        sync_dir(jobs)?;
        remove(&jobs.join(".pending"))?;
        sync_dir(jobs)?;
        ctx.log(Level::Info, &format!("Downloaded {}", path.display()));
        Ok(self.response)
    }
}

pub(super) fn publish(
    jobs: &Path,
    key: String,
    part: PathBuf,
    response: Response,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let identity = Identity::from(&fs::metadata(&part)?);
    if let Some(folder) = part.parent() {
        sync_dir(folder)?;
    }
    let pending = Pending {
        key,
        part,
        identity,
        response,
    };
    write_record(&jobs.join(".pending"), &pending)?;
    sync_dir(jobs)?;
    pending.finish(jobs, ctx)
}

pub(super) fn recover(jobs: &Path, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
    let pending = match read_record::<Pending>(&jobs.join(".pending")) {
        Ok(Some(pending)) => pending,
        Ok(None) => return Ok(()),
        Err(error) if permanent(&error) => {
            ctx.log(
                Level::Red,
                &format!("Cannot finish the pending download: {error}"),
            );
            quarantine(jobs)?;
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    match pending.finish(jobs, ctx) {
        Ok(_) => Ok(()),
        Err(error) if permanent(&error) => {
            ctx.log(
                Level::Red,
                &format!("Cannot finish the pending download: {error}"),
            );
            quarantine(jobs)?;
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn permanent(error: &Error) -> bool {
    match error {
        Error::Record(_) => true,
        Error::Io(error) => matches!(
            error.kind(),
            io::ErrorKind::InvalidData
                | io::ErrorKind::InvalidInput
                | io::ErrorKind::IsADirectory
                | io::ErrorKind::NotADirectory
        ),
        _ => false,
    }
}

fn quarantine(jobs: &Path) -> io::Result<()> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let base = format!(".pending.failed-{millis}");
    let mut name = base.clone();
    let mut suffix = 2;
    while fs::symlink_metadata(jobs.join(&name)).is_ok() {
        name = format!("{base}-{suffix}");
        suffix += 1;
    }
    fs::rename(jobs.join(".pending"), jobs.join(name))?;
    sync_dir(jobs)
}

pub(super) fn failed_parts(jobs: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(jobs)? {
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
            paths.push(pending.part);
        }
    }
    Ok(paths)
}

fn warn(ctx: &mut dyn Ctx<Response>, warnings: &mut Vec<String>, path: &Path, error: &io::Error) {
    let message = format!("Skipped {}: {error}", path.display());
    ctx.log(Level::Yellow, &message);
    warnings.push(message);
}

pub(super) fn prune(
    dir: &Path,
    job_age: Option<Duration>,
    part_age: Duration,
    protected: &[PathBuf],
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) -> Result<(), Error> {
    let now = SystemTime::now();
    for entry in fs::read_dir(dir)? {
        check_stop(ctx)?;
        ctx.progress();
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warn(ctx, warnings, dir, &error);
                continue;
            }
        };
        let filename = entry.file_name();
        let Some(name) = filename.to_str() else {
            continue;
        };
        let path = entry.path();
        if protected.contains(&path) {
            continue;
        }
        let part = keyed(name, PART_PREFIX);
        let age = if part {
            part_age
        } else if keyed(name, VALIDATOR_PREFIX) {
            let hash = name.trim_start_matches(VALIDATOR_PREFIX);
            match path_exists(&part_path(dir, hash)) {
                Ok(true) => continue,
                Ok(false) => part_age,
                Err(error) => {
                    warn(ctx, warnings, &path, &error);
                    continue;
                }
            }
        } else if let Some(age) = job_age.filter(|_| keyed(name, "job-")) {
            age
        } else if name
            .strip_prefix('.')
            .and_then(|name| name.split_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty())
        {
            Duration::from_secs(3_600)
        } else {
            continue;
        };
        let cleanup = || -> io::Result<bool> {
            let Some(metadata) = regular_file(&path)? else {
                return Ok(false);
            };
            if !now
                .duration_since(metadata.modified()?)
                .is_ok_and(|elapsed| elapsed > age)
            {
                return Ok(false);
            }
            fs::remove_file(&path)?;
            Ok(true)
        };
        match cleanup() {
            Ok(true) => {
                if part && let Err(error) = remove(&validator_path(&path)) {
                    warn(ctx, warnings, &validator_path(&path), &error);
                }
                ctx.log(Level::Info, &format!("Removed old file {}", path.display()));
            }
            Ok(false) => {}
            Err(error) => warn(ctx, warnings, &path, &error),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(unix)]
pub(super) mod native_path {
    use std::ffi::OsString;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(path.as_os_str().as_bytes())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
        Vec::<u8>::deserialize(deserializer).map(|bytes| OsString::from_vec(bytes).into())
    }
}
