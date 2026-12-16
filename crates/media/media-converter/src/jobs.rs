use super::*;
use std::ffi::OsString;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn key(id: &str) -> String {
    let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("job-{hex}")
}

pub(super) fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, Error> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(Error::InvalidRecord),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn prune(
    folder: &Path,
    retention: Option<Duration>,
    protected: &[PathBuf],
    ctx: &mut dyn Ctx<Response>,
) -> io::Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let temporary = name
            .strip_prefix('.')
            .and_then(|name| name.rsplit_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
        let age = if temporary {
            Duration::from_secs(3600)
        } else if let Some(retention) = retention.filter(|_| is_key(&name)) {
            retention
        } else {
            continue;
        };
        if entry.file_type()?.is_file()
            && !(temporary && protected.contains(&entry.path()))
            && now
                .duration_since(entry.metadata()?.modified()?)
                .is_ok_and(|elapsed| elapsed > age)
        {
            fs::remove_file(entry.path())?;
            if temporary {
                ctx.log(
                    Level::Info,
                    &format!("Removed old temp file {}", entry.path().display()),
                );
            }
        }
    }
    Ok(())
}

fn is_key(name: &str) -> bool {
    name.strip_prefix("job-").is_some_and(|id| {
        id.len().is_multiple_of(2) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

pub(super) struct Temp {
    pub path: PathBuf,
    remove_on_drop: bool,
}

impl Temp {
    pub fn new(target: &Path, keep_extension: bool) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = target
            .file_name()
            .ok_or_else(|| io::Error::other("missing file name"))?;
        loop {
            let mut temp = OsString::from(".");
            temp.push(name);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            temp.push(format!(".tmp-{}-{id}", std::process::id()));
            if let Some(extension) = target.extension().filter(|_| keep_extension) {
                temp.push(".");
                temp.push(extension);
            }
            let path = target.with_file_name(temp);
            match File::create_new(&path) {
                Ok(_) => {
                    return Ok(Self {
                        path,
                        remove_on_drop: true,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if self.remove_on_drop {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Identity(u64, u64);

pub(super) fn identity(path: &Path) -> io::Result<Option<Identity>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(Identity(metadata.dev(), metadata.ino()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[derive(Serialize, Deserialize)]
struct PendingFile {
    temp: PathBuf,
    target: PathBuf,
    staged: Identity,
    previous: Option<Identity>,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    key: String,
    files: Vec<PendingFile>,
    response: Response,
}

fn write_record(path: &Path, record: &impl Serialize) -> Result<(), Error> {
    let bytes = serde_json::to_vec(record).map_err(Error::InvalidRecord)?;
    let temp = Temp::new(path, false)?;
    let mut file = File::options().write(true).open(&temp.path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    fs::rename(&temp.path, path)?;
    Ok(())
}

pub(super) fn publish(
    jobs: &Path,
    key: String,
    mut staged: Vec<(Temp, PathBuf)>,
    skipped: Vec<String>,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let mut files = Vec::new();
    let mut paths = Vec::new();
    for (temp, target) in &staged {
        let parent = target
            .parent()
            .ok_or_else(|| Error::Conflict(target.clone()))?;
        sync_dir(parent)?;
        let previous = identity(target)?;
        if fs::symlink_metadata(target).is_ok_and(|metadata| !metadata.is_file()) {
            return Err(Error::Conflict(target.clone()));
        }
        files.push(PendingFile {
            temp: temp.path.clone(),
            target: target.clone(),
            staged: identity(&temp.path)?.ok_or_else(|| Error::Conflict(temp.path.clone()))?,
            previous,
        });
        paths.push(target.clone());
    }
    let pending = Pending {
        key,
        files,
        response: Response {
            files: paths,
            skipped,
        },
    };
    write_record(&jobs.join(".pending"), &pending)?;
    // Once the journal is visible, recovery owns the staged files.
    for (temp, _) in &mut staged {
        temp.remove_on_drop = false;
    }
    sync_dir(jobs)?;
    finish(jobs, pending, ctx)
}

fn finish(jobs: &Path, pending: Pending, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    if !is_key(&pending.key) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid pending job key").into());
    }
    let reply = jobs.join(&pending.key);
    if let Some(response) = read(&reply)? {
        clear(jobs)?;
        return Ok(response);
    }

    for file in &pending.files {
        let current = identity(&file.target)?;
        if current.as_ref() != Some(&file.staged) {
            if current != file.previous || identity(&file.temp)?.as_ref() != Some(&file.staged) {
                return Err(Error::Conflict(file.target.clone()));
            }
            fs::rename(&file.temp, &file.target)?;
        }
        let parent = file
            .target
            .parent()
            .ok_or_else(|| Error::Conflict(file.target.clone()))?;
        sync_dir(parent)?;
    }
    write_record(&reply, &pending.response)?;
    sync_dir(jobs)?;
    clear(jobs)?;
    ctx.log(
        Level::Info,
        &format!("Wrote {} media files", pending.response.files.len()),
    );
    Ok(pending.response)
}

fn clear(jobs: &Path) -> io::Result<()> {
    fs::remove_file(jobs.join(".pending"))?;
    sync_dir(jobs)
}

pub(super) fn recover(jobs: &Path, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
    let pending = match read(&jobs.join(".pending")) {
        Ok(pending) => pending,
        Err(error @ Error::InvalidRecord(_)) => {
            ctx.log(
                Level::Red,
                &format!("Cannot finish the pending media-converter job: {error}"),
            );
            quarantine(jobs)?;
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    if let Some(pending) = pending {
        match finish(jobs, pending, ctx) {
            Ok(_) => {}
            Err(error @ (Error::InvalidRecord(_) | Error::Conflict(_))) => {
                ctx.log(
                    Level::Red,
                    &format!("Cannot finish the pending media-converter job: {error}"),
                );
                quarantine(jobs)?;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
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

pub(super) fn failed_temps(jobs: &Path) -> io::Result<Vec<PathBuf>> {
    #[derive(Deserialize)]
    struct FailedFile {
        temp: PathBuf,
    }
    #[derive(Deserialize)]
    struct Failed {
        files: Vec<FailedFile>,
    }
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
        if let Ok(failed) = serde_json::from_slice::<Failed>(&bytes) {
            paths.extend(failed.files.into_iter().map(|file| file.temp));
        }
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Scratch;

    #[test]
    fn recovers_a_partly_published_job_without_reencoding() {
        let mut scratch = Scratch::new();
        let jobs = scratch.0.data_dir.join("jobs");
        let folder = scratch.0.data_dir.join("output");
        fs::create_dir(&jobs).unwrap();
        fs::create_dir(&folder).unwrap();

        let mut files = Vec::new();
        let mut paths = Vec::new();
        for name in ["piece-1.mp4", "piece-2.mp4"] {
            let target = folder.join(name);
            let mut temp = Temp::new(&target, true).unwrap();
            fs::write(&temp.path, name).unwrap();
            files.push(PendingFile {
                temp: temp.path.clone(),
                target: target.clone(),
                staged: identity(&temp.path).unwrap().unwrap(),
                previous: None,
            });
            paths.push(target);
            temp.remove_on_drop = false;
        }
        let pending = Pending {
            key: key("job-1"),
            files,
            response: Response {
                files: paths,
                skipped: vec![],
            },
        };
        write_record(&jobs.join(".pending"), &pending).unwrap();
        fs::rename(&pending.files[0].temp, &pending.files[0].target).unwrap();

        let input = scratch.0.data_dir.join("absent.mkv");
        let reply = scratch
            .call(Request::Split {
                input,
                output: "piece.mp4".into(),
                points_ms: vec![2000],
            })
            .unwrap();
        assert_eq!(reply, pending.response);
        assert_eq!(fs::read(&reply.files[0]).unwrap(), b"piece-1.mp4");
        assert_eq!(fs::read(&reply.files[1]).unwrap(), b"piece-2.mp4");
        assert!(!jobs.join(".pending").exists());
        assert!(!scratch.0.data_dir.join("calls").exists());
    }
}
