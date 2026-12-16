use super::{Ctx, Error, Level, Response, created};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tempfile::TempPath;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Identity {
    device: u64,
    inode: u64,
}

impl Identity {
    fn at(path: &Path) -> io::Result<Option<Self>> {
        match fs::symlink_metadata(path) {
            Ok(metadata) => Ok(Some(Self {
                device: metadata.dev(),
                inode: metadata.ino(),
            })),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Pending {
    key: String,
    staged: PathBuf,
    identity: Identity,
    response: Response,
}

pub(super) fn key(id: &str) -> Result<String, Error> {
    if id.is_empty() || id.len() > 120 {
        return Err(Error::InvalidRequest("job ID must contain 1 to 120 bytes"));
    }
    let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("job-{hex}"))
}

pub(super) fn is_reply(name: &str) -> bool {
    name.strip_prefix("job-").is_some_and(|hex| {
        !hex.is_empty()
            && hex.len().is_multiple_of(2)
            && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

pub(super) fn is_temp(name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|name| name.split_once(".tmp-"))
        .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty())
}

pub(super) fn prune(
    folder: &Path,
    age: Duration,
    matches: fn(&str) -> bool,
    protected: &[PathBuf],
    ctx: &mut dyn Ctx<Response>,
) -> io::Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        ctx.progress();
        if entry.file_name().to_str().is_some_and(matches)
            && entry.file_type()?.is_file()
            && !protected.contains(&entry.path())
            && now
                .duration_since(entry.metadata()?.modified()?)
                .is_ok_and(|elapsed| elapsed > age)
        {
            fs::remove_file(entry.path())?;
            ctx.log(
                Level::Info,
                &format!("Removed old file {}", entry.path().display()),
            );
        }
    }
    Ok(())
}

fn read_record(path: &Path) -> Result<Option<Pending>, Error> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(Error::Record),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn reply(jobs: &Path, key: &str) -> Result<Option<Response>, Error> {
    Ok(read_record(&jobs.join(key))?.map(|record| record.response))
}

pub(super) fn recover(jobs: &Path, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
    let record = match read_record(&jobs.join(".pending")) {
        Ok(record) => record,
        Err(error @ Error::Record(_)) => {
            ctx.log(
                Level::Red,
                &format!("Cannot finish the pending document-converter job: {error}"),
            );
            quarantine(jobs)?;
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    let Some(record) = record else {
        return Ok(());
    };
    match finish(jobs, record, ctx) {
        Ok(_) => {}
        Err(Error::OutputExists(path)) => {
            ctx.log(
                Level::Yellow,
                &format!("Output already exists: {}", path.display()),
            );
        }
        Err(error @ (Error::Record(_) | Error::Conflict(_))) => {
            ctx.log(
                Level::Red,
                &format!("Cannot finish the pending document-converter job: {error}"),
            );
            quarantine(jobs)?;
        }
        Err(error) => return Err(error),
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
    struct Failed {
        staged: PathBuf,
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
            paths.push(failed.staged);
        }
    }
    Ok(paths)
}

fn sync_dir(directory: &Path) -> io::Result<()> {
    File::open(directory)?.sync_all()
}

pub(super) fn publish(
    jobs: &Path,
    key: String,
    staged: TempPath,
    destination: PathBuf,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let record = Pending {
        key,
        staged: staged.to_path_buf(),
        identity: Identity::at(&staged)?.ok_or_else(|| Error::Conflict(staged.to_path_buf()))?,
        response: Response {
            path: destination,
            bytes: fs::metadata(&staged)?.len(),
        },
    };
    let mut journal = tempfile::Builder::new()
        .prefix(".pending.tmp-")
        .tempfile_in(jobs)?;
    serde_json::to_writer(&mut journal, &record).map_err(Error::Record)?;
    journal.flush()?;
    journal.as_file().sync_all()?;

    // Once the journal is durable, recovery owns the staged output.
    staged.keep().map_err(|error| error.error)?;
    sync_dir(parent(&record.staged)?)?;
    journal
        .persist(jobs.join(".pending"))
        .map_err(|error| error.error)?;
    sync_dir(jobs)?;
    finish(jobs, record, ctx)
}

fn parent(path: &Path) -> Result<&Path, Error> {
    path.parent().ok_or_else(|| Error::Conflict(path.into()))
}

fn finish(jobs: &Path, record: Pending, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let target = &record.response.path;
    let pending = jobs.join(".pending");
    if !is_reply(&record.key)
        || !target.is_absolute()
        || record.staged.parent() != target.parent()
        || !record
            .staged
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(is_temp)
    {
        return Err(Error::Conflict(pending));
    }

    // The inode survives the rename, so a crash after publishing does not
    // cause a second conversion or replace somebody else's document.
    if Identity::at(target)?.as_ref() != Some(&record.identity) {
        if Identity::at(&record.staged)?.as_ref() != Some(&record.identity) {
            return Err(Error::Conflict(record.staged));
        }
        match renameat_with(CWD, &record.staged, CWD, target, RenameFlags::NOREPLACE) {
            Ok(()) => {}
            Err(rustix::io::Errno::EXIST) => {
                fs::remove_file(&pending)?;
                sync_dir(jobs)?;
                fs::remove_file(&record.staged)?;
                return Err(Error::OutputExists(target.clone()));
            }
            Err(error) => return Err(io::Error::from(error).into()),
        }
    }

    sync_dir(parent(target)?)?;
    let journal = File::options().write(true).open(&pending)?;
    journal.set_modified(SystemTime::now())?;
    journal.sync_all()?;
    fs::rename(&pending, jobs.join(record.key))?;
    sync_dir(jobs)?;
    created(target, ctx);
    Ok(record.response)
}

#[cfg(test)]
pub(super) fn simulate_crash(data: &Path, published: bool) -> Response {
    let jobs = data.join("jobs");
    let output = data.join("output");
    fs::create_dir_all(&jobs).unwrap();
    fs::create_dir_all(&output).unwrap();
    let staged = output.join(".recovered.pdf.tmp-crash");
    fs::write(&staged, b"converted").unwrap();
    let identity = Identity::at(&staged).unwrap().unwrap();
    let destination = output.join("recovered.pdf");
    if published {
        fs::rename(&staged, &destination).unwrap();
    }
    let record = Pending {
        key: key("job-1").unwrap(),
        staged,
        identity,
        response: Response {
            path: destination,
            bytes: 9,
        },
    };
    fs::write(jobs.join(".pending"), serde_json::to_vec(&record).unwrap()).unwrap();
    record.response
}
