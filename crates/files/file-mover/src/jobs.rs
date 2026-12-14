use super::*;
use files::{Identity, Snapshot};
use std::collections::HashSet;
use std::fs::File;
use std::io::Write;

#[derive(Serialize, Deserialize)]
struct Job {
    request: Request,
    record: PathBuf,
    next: usize,
    pending: Option<Plan>,
    response: Response,
    done: bool,
}

impl Job {
    fn into_result(self) -> Result<Response, Error> {
        if self.response.operations.is_empty()
            && self.response.skipped.len() == self.request.paths().len()
        {
            return Err(Error::AllSkipped(self.response.skipped));
        }
        Ok(self.response)
    }
}

#[derive(Serialize, Deserialize)]
struct Plan {
    operation: Operation,
    source: Snapshot,
    transfer: Option<Transfer>,
    old_info: Option<(PathBuf, Snapshot)>,
}

#[derive(Serialize, Deserialize)]
struct Transfer {
    target: PathBuf,
    temp: PathBuf,
    staged: Option<Snapshot>,
    trash_info: Option<(PathBuf, String)>,
}

pub(super) fn run(
    request: Request,
    data: &Path,
    jobs: &Path,
    records: &Path,
    trash: &Path,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let key = blake3::hash(ctx.job_id().as_bytes()).to_hex();
    let path = jobs.join(key.as_str());
    let mut job = match load(&path)? {
        Some(job) if job.request != request => return Err(Error::JobMismatch),
        Some(job) if job.done => return job.into_result(),
        Some(job) => job,
        None => Job {
            request,
            record: target(
                &records.join(format!("{}-{key}", epoch_ms(SystemTime::now())?)),
                Conflict::KeepBoth,
                None,
            )?,
            next: 0,
            pending: None,
            response: Response::default(),
            done: false,
        },
    };

    while !job.response.stopped
        && let Some(source) = job.request.paths().get(job.next)
    {
        if job.pending.is_none() {
            if ctx.stopping() {
                job.response.stopped = true;
                break;
            }
            let stage_id = format!("{key}-{}", job.next);
            match plan(&job.request, source, data, trash, &stage_id) {
                Ok(plan) => {
                    job.pending = Some(plan);
                    save(&path, &job)?;
                }
                Err(error) => {
                    skip(&mut job.response, source.clone(), error, ctx);
                    job.next += 1;
                    save(&path, &job)?;
                    ctx.progress();
                    continue;
                }
            }
        }

        if let Some(plan) = job.pending.as_mut()
            && let Some(transfer) = plan.transfer.as_mut()
            && transfer.staged.is_none()
        {
            // A crash before the staging record was synced leaves an unverified copy.
            match files::stage(&plan.operation.source, &plan.source, &transfer.temp, ctx) {
                Ok(snapshot) => {
                    transfer.staged = Some(snapshot);
                    save(&path, &job)?;
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    files::discard(&transfer.temp)?;
                    ctx.log(
                        Level::Info,
                        &format!("Removed unfinished copy {}", transfer.temp.display()),
                    );
                    continue;
                }
                Err(error) => {
                    files::discard(&transfer.temp)?;
                    job.pending = None;
                    if error.kind() == io::ErrorKind::Interrupted && ctx.stopping() {
                        job.response.stopped = true;
                        break;
                    }
                    skip(&mut job.response, source.clone(), error, ctx);
                    job.next += 1;
                    save(&path, &job)?;
                    ctx.progress();
                    continue;
                }
            }
        }

        let mut discard = None;
        if let Some(plan) = job.pending.take() {
            match finish(&plan)? {
                true => {
                    ctx.log(
                        Level::Info,
                        &format!(
                            "{:?} {}",
                            plan.operation.action,
                            plan.operation.source.display()
                        ),
                    );
                    job.response.operations.push(plan.operation);
                }
                false => {
                    skip(
                        &mut job.response,
                        source.clone(),
                        "destination appeared during copy",
                        ctx,
                    );
                    discard = plan.transfer.map(|transfer| transfer.temp);
                }
            }
        }
        job.next += 1;
        save(&path, &job)?;
        if let Some(temp) = discard {
            files::discard(&temp)?;
            files::sync_parent(&temp)?;
        }
        ctx.progress();
    }

    save(&path, &job)?;
    // Keep the operation log when the reply cache expires.
    atomic_write(&job.record, &serde_json::to_vec(&job.response)?)?;
    job.done = true;
    save(&path, &job)?;
    job.into_result()
}

fn skip(
    response: &mut Response,
    path: PathBuf,
    reason: impl fmt::Display,
    ctx: &mut dyn Ctx<Response>,
) {
    let reason = reason.to_string();
    ctx.log(
        Level::Yellow,
        &format!("Skipped {}: {reason}", path.display()),
    );
    response.skipped.push(Skipped { path, reason });
}

fn plan(
    request: &Request,
    source: &Path,
    data: &Path,
    trash: &Path,
    key: &str,
) -> io::Result<Plan> {
    if !source.is_absolute() {
        return Err(invalid("expected an absolute file path"));
    }
    let name = source
        .file_name()
        .ok_or_else(|| invalid("expected a file name"))?;
    let parent = source
        .parent()
        .ok_or_else(|| invalid("expected a parent directory"))?
        .canonicalize()?;
    let source = parent.join(name);
    if source.starts_with(data.join("jobs")) || source.starts_with(data.join("records")) {
        return Err(invalid("file-mover records cannot be changed"));
    }
    let snapshot = Snapshot::read(&source)?;
    let trash_root = match request {
        Request::Trash { .. } => Some(files::trash_dirs(trash)?),
        Request::Move { .. } | Request::Delete { .. } => match trash.canonicalize() {
            Ok(root) => Some(root),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        },
        Request::Copy { .. } => None,
    };

    let mut old_info = None;
    if let Some(root) = &trash_root
        && parent == root.join("files")
    {
        if matches!(request, Request::Trash { .. }) {
            return Err(invalid("file is already in the trash"));
        }
        if !fs::symlink_metadata(root.join("info"))?.is_dir() {
            return Err(invalid("expected a trash info directory"));
        }
        let info = files::info_path(root, name);
        old_info = Some((info.clone(), Snapshot::read(&info)?));
    }

    let (action, transfer) = match request {
        Request::Copy {
            destination,
            conflict,
            ..
        }
        | Request::Move {
            destination,
            conflict,
            ..
        } => {
            let action = if matches!(request, Request::Copy { .. }) {
                Action::Copy
            } else {
                Action::Move
            };
            let destination = destination.canonicalize()?;
            if !destination.is_dir() {
                return Err(invalid("destination must be a directory"));
            }
            if destination.starts_with(data.join("jobs"))
                || destination.starts_with(data.join("records"))
            {
                return Err(invalid("file-mover records cannot be changed"));
            }
            let target = target(&destination.join(name), *conflict, None)?;
            (action, Some(transfer(target, key, None)))
        }
        Request::Trash { .. } => {
            let root = trash_root
                .as_ref()
                .ok_or_else(|| invalid("missing trash root"))?;
            if root.starts_with(data.join("jobs")) || root.starts_with(data.join("records")) {
                return Err(invalid("trash cannot share the file-mover record folders"));
            }
            let target = target(
                &root.join("files").join(name),
                Conflict::KeepBoth,
                Some(root),
            )?;
            let name = target
                .file_name()
                .ok_or_else(|| invalid("expected a trash file name"))?;
            let info = (files::info_path(root, name), files::trash_info(&source));
            (Action::Trash, Some(transfer(target, key, Some(info))))
        }
        Request::Delete { .. } if old_info.is_some() => (Action::Delete, None),
        Request::Delete { .. } => {
            return Err(invalid(
                "permanent deletion requires a file in the configured trash",
            ));
        }
    };

    Ok(Plan {
        operation: Operation {
            action,
            source,
            destination: transfer.as_ref().map(|item| item.target.clone()),
            time_ms: epoch_ms(SystemTime::now())?,
            bytes: snapshot.len(),
        },
        source: snapshot,
        transfer,
        old_info,
    })
}

fn transfer(target: PathBuf, key: &str, trash_info: Option<(PathBuf, String)>) -> Transfer {
    // Use a short staging basename so long file names can still be copied.
    let temp = files::temporary(&target.with_file_name("file-mover"), key);
    Transfer {
        target,
        temp,
        staged: None,
        trash_info,
    }
}

const MAX_NAME_ATTEMPTS: u64 = 10_000;

fn target(base: &Path, conflict: Conflict, trash: Option<&Path>) -> io::Result<PathBuf> {
    let name = base
        .file_name()
        .ok_or_else(|| invalid("expected a destination name"))?;
    for index in 0..=MAX_NAME_ATTEMPTS {
        let candidate = if index == 0 {
            base.to_path_buf()
        } else {
            let mut renamed = name.to_os_string();
            renamed.push(format!(".{index}"));
            base.with_file_name(renamed)
        };
        let candidate_name = candidate
            .file_name()
            .ok_or_else(|| invalid("expected a destination name"))?;
        if Identity::at(&candidate)?.is_none()
            && trash
                .map(|root| Identity::at(&files::info_path(root, candidate_name)))
                .transpose()?
                .flatten()
                .is_none()
        {
            return Ok(candidate);
        }
        if conflict == Conflict::Skip {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "destination already exists",
            ));
        }
    }
    Err(io::Error::other("no free destination name"))
}

fn finish(plan: &Plan) -> io::Result<bool> {
    if let Some(transfer) = &plan.transfer {
        let staged = transfer
            .staged
            .as_ref()
            .ok_or_else(|| invalid("missing verified copy"))?;
        if staged.is_at(&transfer.temp)? {
            staged.check_published(&transfer.temp)?;
            match files::publish(&transfer.temp, &transfer.target) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    // Keep the staged inode until the skip is saved. A retry must
                    // never mistake a different destination for this job's copy.
                    return Ok(false);
                }
                Err(error) => return Err(error),
            }
        }
        staged.check_published(&transfer.target)?;
        files::sync_parent(&transfer.target)?;
        if let Some((path, contents)) = &transfer.trash_info {
            write_trash_info(path, contents)?;
        }
    }
    if plan.operation.action != Action::Copy {
        plan.source.remove(&plan.operation.source)?;
        if let Some((path, snapshot)) = &plan.old_info {
            snapshot.remove(path)?;
        }
    }
    Ok(true)
}

fn write_trash_info(path: &Path, contents: &str) -> io::Result<()> {
    let temp = files::temporary(
        &path.with_file_name("file-mover-info"),
        &blake3::hash(contents.as_bytes()).to_hex()[..],
    );
    files::discard(&temp)?;
    write_synced(&temp, contents.as_bytes())?;
    match files::publish(&temp, path) {
        Ok(()) => files::sync_parent(path),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            files::discard(&temp)?;
            let metadata = fs::symlink_metadata(path)?;
            if metadata.is_file()
                && metadata.len() == contents.len() as u64
                && fs::read(path)? == contents.as_bytes()
            {
                files::sync_parent(path)
            } else {
                Err(error)
            }
        }
        Err(error) => Err(error),
    }
}

fn load(path: &Path) -> Result<Option<Job>, Error> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn save(path: &Path, job: &Job) -> Result<(), Error> {
    atomic_write(path, &serde_json::to_vec(job)?)?;
    Ok(())
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = files::temporary(path, "write");
    files::discard(&temp)?;
    write_synced(&temp, bytes)?;
    fs::rename(temp, path)?;
    files::sync_parent(path)
}

pub(super) fn clean(
    data: &Path,
    jobs: &Path,
    records: &Path,
    trash: &Path,
    retention: Duration,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Error> {
    let mut active = HashSet::new();
    for entry in fs::read_dir(jobs)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.len() != 64
            || !name.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit)
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        // Pending jobs are kept until they are retried, even past reply retention.
        if let Ok(Some(job)) = load(&entry.path()) {
            if job.done && older(&entry.metadata()?, retention)? {
                fs::remove_file(entry.path())?;
                files::sync_dir(jobs)?;
            }
            if let Some(transfer) = job.pending.and_then(|plan| plan.transfer) {
                active.insert(transfer.temp);
            }
        }
        ctx.progress();
    }

    let mut folders = vec![
        data.to_path_buf(),
        jobs.to_path_buf(),
        records.to_path_buf(),
    ];
    if trash
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_dir())
    {
        let root = trash.canonicalize()?;
        folders.extend([root.join("files"), root.join("info")]);
    }
    for folder in folders {
        if !folder
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_dir())
        {
            continue;
        }
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.')
                && name
                    .split_once(".tmp-")
                    .is_some_and(|(base, id)| base.len() > 1 && !id.is_empty())
                && (folder.starts_with(data) || name.starts_with(".file-mover"))
                && entry.file_type()?.is_file()
                && !active.contains(&entry.path())
                && older(&entry.metadata()?, Duration::from_secs(3600))?
            {
                fs::remove_file(entry.path())?;
                files::sync_parent(&entry.path())?;
                ctx.log(
                    Level::Info,
                    &format!("Removed old temp file {}", entry.path().display()),
                );
            }
            ctx.progress();
        }
    }
    Ok(())
}

fn older(metadata: &fs::Metadata, age: Duration) -> io::Result<bool> {
    Ok(metadata
        .modified()?
        .elapsed()
        .is_ok_and(|elapsed| elapsed > age))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Scratch;

    fn published_move() -> (Scratch, PathBuf, Request) {
        let mut scratch = Scratch::new();
        let source = scratch.file("source", b"original");
        let request = Request::Move {
            files: vec![source.clone()],
            destination: scratch.destination.clone(),
            conflict: Conflict::KeepBoth,
        };
        let key = blake3::hash(scratch.ctx.job_id.as_bytes()).to_hex();
        let mut pending = plan(
            &request,
            &source,
            &scratch.ctx.data_dir,
            &scratch.trash,
            key.as_str(),
        )
        .unwrap();
        let transfer = pending.transfer.as_mut().unwrap();
        transfer.staged =
            Some(files::stage(&source, &pending.source, &transfer.temp, &mut scratch.ctx).unwrap());
        files::publish(&transfer.temp, &transfer.target).unwrap();
        let jobs = scratch.ctx.data_dir.join("jobs");
        fs::create_dir(&jobs).unwrap();
        save(
            &jobs.join(key.as_str()),
            &Job {
                request,
                record: scratch.ctx.data_dir.join("records/test"),
                next: 0,
                pending: Some(pending),
                response: Response::default(),
                done: false,
            },
        )
        .unwrap();

        let request = Request::Move {
            files: vec![source.clone()],
            destination: scratch.destination.clone(),
            conflict: Conflict::KeepBoth,
        };
        (scratch, source, request)
    }

    #[test]
    fn resumes_a_move_after_publication() {
        let (mut scratch, source, request) = published_move();
        let reply = crate::run(request, &mut scratch.ctx).unwrap();
        assert_eq!(reply.operations.len(), 1);
        assert!(!source.exists());
        assert_eq!(
            fs::read(scratch.destination.join("source")).unwrap(),
            b"original"
        );
        assert!(!scratch.destination.join("source.1").exists());
    }
    #[test]
    fn changed_published_copy_keeps_the_original_on_retry() {
        let (mut scratch, source, request) = published_move();
        fs::write(scratch.destination.join("source"), b"changed copy").unwrap();
        assert!(matches!(
            crate::run(request, &mut scratch.ctx),
            Err(Error::Io(_))
        ));
        assert_eq!(fs::read(source).unwrap(), b"original");
    }
}
