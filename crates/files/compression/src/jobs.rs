use super::*;
use std::fs::{OpenOptions, TryLockError};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::time::{SystemTime, UNIX_EPOCH};

const TEMP_AGE: Duration = Duration::from_secs(3_600);

pub(super) struct Jobs {
    dir: PathBuf,
    output: PathBuf,
    key: String,
    _lock: File,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    key: String,
    stage: String,
    device: u64,
    inode: u64,
    reply: Response,
}

impl Jobs {
    pub(super) fn open(ctx: &mut dyn Ctx<Response>, retention: Duration) -> Result<Self, Error> {
        let data = ctx.data_dir().canonicalize()?;
        let dir = data.join("jobs");
        let output = data.join("output");
        fs::create_dir_all(&dir)?;
        fs::create_dir_all(&output)?;
        sync_dir(&data)?;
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
        let hex: String = ctx
            .job_id()
            .bytes()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let jobs = Self {
            dir,
            output,
            key: format!("job-{hex}"),
            _lock: lock,
        };
        jobs.recover(ctx)?;
        let protected = jobs.failed_temps()?;
        for folder in [&data, &jobs.dir, &jobs.output] {
            prune(
                folder,
                TEMP_AGE,
                |name| is_temp(name) && !protected.contains(&folder.join(name)),
                *folder == jobs.output,
                |path| {
                    ctx.log(Level::Info, &format!("Removed old temp {}", path.display()));
                },
            )?;
        }
        prune(&jobs.dir, retention, is_key, false, |_| {})?;
        Ok(jobs)
    }

    fn recover(&self, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
        let path = self.dir.join(".pending");
        let pending = match read::<Pending>(&path) {
            Ok(Some(pending)) => pending,
            Ok(None) => return Ok(()),
            Err(error @ Error::JobRecord(_)) => {
                ctx.log(
                    Level::Red,
                    &format!("Cannot finish the pending compression job: {error}"),
                );
                self.quarantine()?;
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        match self.finish(&pending, ctx) {
            Ok(()) => Ok(()),
            Err(error @ Error::JobRecord(_)) => {
                ctx.log(
                    Level::Red,
                    &format!("Cannot finish the pending compression job: {error}"),
                );
                self.quarantine()?;
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn quarantine(&self) -> io::Result<()> {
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
        sync_dir(&self.dir)
    }

    fn failed_temps(&self) -> io::Result<Vec<PathBuf>> {
        let mut paths = Vec::new();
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
            if let Ok(pending) = serde_json::from_slice::<Pending>(&bytes)
                && is_temp(&pending.stage)
                && !pending.stage.contains(['/', '\\'])
            {
                paths.push(self.output.join(&pending.stage));
            }
        }
        Ok(paths)
    }

    pub(super) fn reply(&self) -> Result<Option<Response>, Error> {
        read(&self.dir.join(&self.key))
    }

    pub(super) fn pack(
        &self,
        format: Format,
        files: &[PathBuf],
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<Response, Error> {
        let mut stage = tempfile::Builder::new()
            .prefix(".archive.tmp-")
            .tempfile_in(&self.output)?;
        let skipped = formats::pack(format, files, stage.as_file_mut(), ctx)?;
        check_stop(ctx)?;
        stage.as_file().sync_all()?;
        let name = stage_name(stage.path())?;
        let archive = self.output.join(format!(
            "archive-{}.{}",
            &name[".archive.tmp-".len()..],
            format.extension()
        ));
        let (_, path) = stage.keep().map_err(|error| error.error)?;
        self.publish(&path, Response::Packed { archive, skipped }, ctx)
    }

    pub(super) fn unpack(
        &self,
        archive: &Path,
        min_free_mib: u64,
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<Response, Error> {
        let stage = tempfile::Builder::new()
            .prefix(".unpacked.tmp-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(&self.output)?;
        let (_, skipped) = formats::inspect(archive, Some(stage.path()), min_free_mib, ctx)?;
        check_stop(ctx)?;
        sync_tree(stage.path(), ctx)?;
        let name = stage_name(stage.path())?;
        let folder = self
            .output
            .join(format!("unpacked-{}", &name[".unpacked.tmp-".len()..]));
        self.publish(&stage.keep(), Response::Unpacked { folder, skipped }, ctx)
    }

    fn publish(
        &self,
        stage: &Path,
        reply: Response,
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<Response, Error> {
        let metadata = fs::symlink_metadata(stage)?;
        let pending = Pending {
            key: self.key.clone(),
            stage: stage_name(stage)?.to_owned(),
            device: metadata.dev(),
            inode: metadata.ino(),
            reply,
        };
        sync_dir(&self.output)?;
        write(&self.dir.join(".pending"), &pending)?;
        self.finish(&pending, ctx)?;
        Ok(pending.reply)
    }

    fn finish(&self, pending: &Pending, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
        let target = match &pending.reply {
            Response::Packed { archive, .. } => archive,
            Response::Unpacked { folder, .. } => folder,
            Response::Listed { .. } => {
                return Err(Error::JobRecord("invalid pending reply".into()));
            }
        };
        if !is_key(&pending.key)
            || !is_temp(&pending.stage)
            || pending.stage.contains(['/', '\\'])
            || target.parent() != Some(&self.output)
            || target.file_name().is_none()
        {
            return Err(Error::JobRecord("invalid pending path or key".into()));
        }
        let record = self.dir.join(&pending.key);
        if read::<Response>(&record)?.is_none() {
            let stage = self.output.join(&pending.stage);
            let matches =
                |meta: &fs::Metadata| (meta.dev(), meta.ino()) == (pending.device, pending.inode);
            match fs::symlink_metadata(target) {
                Ok(meta) if matches(&meta) => {}
                Ok(_) => {
                    return Err(Error::JobRecord(format!(
                        "output already exists: {}",
                        target.display()
                    )));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let staged = fs::symlink_metadata(&stage).map_err(|error| {
                        if error.kind() == io::ErrorKind::NotFound {
                            Error::JobRecord("staged output is missing".into())
                        } else {
                            error.into()
                        }
                    })?;
                    if !matches(&staged) {
                        return Err(Error::JobRecord("staged output changed".into()));
                    }
                    rustix::fs::renameat_with(
                        rustix::fs::CWD,
                        &stage,
                        rustix::fs::CWD,
                        target,
                        rustix::fs::RenameFlags::NOREPLACE,
                    )
                    .map_err(io::Error::from)?;
                }
                Err(error) => return Err(error.into()),
            }
            sync_dir(&self.output)?;
            write(&record, &pending.reply)?;
            ctx.log(Level::Info, &format!("Published {}", target.display()));
        }
        fs::remove_file(self.dir.join(".pending"))?;
        sync_dir(&self.dir)?;
        Ok(())
    }
}

fn stage_name(path: &Path) -> Result<&str, Error> {
    path.file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| Error::JobRecord("invalid staged file name".into()))
}

fn is_key(name: &str) -> bool {
    name.strip_prefix("job-").is_some_and(|hex| {
        hex.len().is_multiple_of(2) && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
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
    directories: bool,
    mut removed: impl FnMut(&Path),
) -> io::Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if !entry.file_name().to_str().is_some_and(&matches) {
            continue;
        }
        let meta = fs::symlink_metadata(entry.path())?;
        if !now
            .duration_since(meta.modified()?)
            .is_ok_and(|elapsed| elapsed > age)
        {
            continue;
        }
        if meta.is_file() {
            fs::remove_file(entry.path())?;
        } else if meta.is_dir() && directories {
            fs::remove_dir_all(entry.path())?;
        } else {
            continue;
        }
        removed(&entry.path());
    }
    Ok(())
}

fn sync_tree(folder: &Path, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
    for entry in fs::read_dir(folder)? {
        check_stop(ctx)?;
        let entry = entry?;
        ctx.progress();
        if entry.file_type()?.is_dir() {
            sync_tree(&entry.path(), ctx)?;
        }
    }
    sync_dir(folder)?;
    Ok(())
}

fn sync_dir(folder: &Path) -> io::Result<()> {
    File::open(folder)?.sync_all()
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, Error> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(record_error),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn write(path: &Path, value: &impl Serialize) -> Result<(), Error> {
    let folder = path
        .parent()
        .ok_or_else(|| Error::JobRecord("missing record folder".into()))?;
    let mut stage = tempfile::Builder::new()
        .prefix(&format!(".{}.tmp-", stage_name(path)?))
        .tempfile_in(folder)?;
    serde_json::to_writer(&mut stage, value).map_err(record_error)?;
    stage.flush()?;
    stage.as_file().sync_all()?;
    stage.persist(path).map_err(|error| error.error)?;
    sync_dir(folder)?;
    Ok(())
}

fn record_error(error: serde_json::Error) -> Error {
    Error::JobRecord(error.to_string())
}
