use super::*;
use serde::de::DeserializeOwned;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

const PENDING: &str = "pending";
static NEXT: AtomicU64 = AtomicU64::new(0);

pub(super) fn key(id: &str) -> String {
    let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("job-{hex}")
}

pub(super) fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, Error> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn temp(target: &Path, name: &str) -> PathBuf {
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    target.with_file_name(format!(".{name}.tmp-{}-{sequence}", std::process::id()))
}

fn write(path: &Path, value: &impl Serialize) -> Result<(), Error> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| Error::InvalidName(path.into()))?;
    let bytes = serde_json::to_vec(value)?;
    let (temporary, mut file) = loop {
        let candidate = temp(path, name);
        match OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&candidate)
        {
            Ok(file) => break (candidate, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    };
    let result = (|| {
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        sync_parent(path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

fn sync_parent(path: &Path) -> Result<(), Error> {
    let folder = path
        .parent()
        .ok_or_else(|| Error::InvalidName(path.into()))?;
    File::open(folder)?.sync_all()?;
    Ok(())
}

pub(super) fn prune(
    folder: &Path,
    retention: Duration,
    replies: bool,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Error> {
    let now = SystemTime::now();
    for entry in fs::read_dir(folder)? {
        tick(ctx)?;
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let temporary = name
            .strip_prefix('.')
            .and_then(|name| name.split_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
        let reply = replies
            && name.strip_prefix("job-").is_some_and(|hex| {
                hex.len().is_multiple_of(2) && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
            });
        if !(temporary || reply) || !entry.file_type()?.is_file() {
            continue;
        }
        let age = if temporary {
            Duration::from_secs(3600)
        } else {
            retention
        };
        if now
            .duration_since(entry.metadata()?.modified()?)
            .is_ok_and(|elapsed| elapsed > age)
        {
            fs::remove_file(entry.path())?;
            if temporary {
                ctx.log(
                    Level::Info,
                    &format!("Removed old temp file {:?}", entry.path()),
                );
            }
        }
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
pub(super) struct Batch {
    pub entries: Vec<(Change, Identity)>,
    pub undone: bool,
}

#[derive(Serialize, Deserialize)]
struct Move {
    change: Change,
    identity: Identity,
    staged: PathBuf,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
enum Phase {
    Stage,
    Publish,
    RollBackPublish,
    RollBackStage,
    Commit,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    id: String,
    undo: Option<String>,
    moves: Vec<Move>,
    phase: Phase,
}

impl Pending {
    fn save(&self, jobs: &Path) -> Result<(), Error> {
        write(&jobs.join(PENDING), self)
    }

    fn advance(&mut self, phase: Phase, jobs: &Path) -> Result<(), Error> {
        self.phase = phase;
        self.save(jobs)
    }

    fn finish(
        mut self,
        jobs: &Path,
        batches: &Path,
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<Option<Response>, Error> {
        if matches!(self.phase, Phase::Stage) {
            if let Err(error) = self.move_files(Phase::Stage, ctx) {
                self.advance(Phase::RollBackStage, jobs)?;
                self.rollback(jobs, ctx)?;
                return Err(error);
            }
            self.advance(Phase::Publish, jobs)?;
        }
        if matches!(self.phase, Phase::Publish) {
            if let Err(error) = self.move_files(Phase::Publish, ctx) {
                self.advance(Phase::RollBackPublish, jobs)?;
                self.rollback(jobs, ctx)?;
                return Err(error);
            }
            self.advance(Phase::Commit, jobs)?;
        }
        if matches!(self.phase, Phase::Commit) {
            return self.commit(jobs, batches, ctx).map(Some);
        }
        self.rollback(jobs, ctx)?;
        Ok(None)
    }

    fn rollback(&mut self, jobs: &Path, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
        if matches!(self.phase, Phase::RollBackPublish) {
            self.move_files(Phase::RollBackPublish, ctx)?;
            self.advance(Phase::RollBackStage, jobs)?;
        }
        self.move_files(Phase::RollBackStage, ctx)?;
        clear(jobs)
    }

    fn move_files(&self, phase: Phase, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
        for item in &self.moves {
            if matches!(phase, Phase::Stage | Phase::Publish) {
                tick(ctx)?;
            } else {
                ctx.progress();
            }
            let Change { from, to } = &item.change;
            if from == to {
                continue;
            }
            let stage = &item.staged;
            // Each phase changes only one end of the staged move.
            // In rollback, the stage path tells us which moves took place.
            match phase {
                Phase::Stage => {
                    if identity(stage)? != Some(item.identity) {
                        relocate(from, stage, item.identity)?;
                    }
                }
                Phase::Publish => {
                    if identity(stage)?.is_some() {
                        relocate(stage, to, item.identity)?;
                    } else if identity(to)? != Some(item.identity) {
                        return Err(Error::Conflict(to.clone()));
                    }
                }
                Phase::RollBackPublish => {
                    if identity(stage)?.is_none() {
                        relocate(to, stage, item.identity)?;
                    }
                }
                Phase::RollBackStage => {
                    if identity(stage)? == Some(item.identity) {
                        relocate(stage, from, item.identity)?;
                    }
                }
                Phase::Commit => {}
            }
            sync_parent(stage)?;
        }
        Ok(())
    }

    fn commit(
        self,
        jobs: &Path,
        batches: &Path,
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<Response, Error> {
        let batch_id = self.undo.as_deref().unwrap_or(&self.id);
        let batch_path = batches.join(key(batch_id));
        let entries: Vec<_> = self
            .moves
            .into_iter()
            .map(|item| (item.change, item.identity))
            .collect();
        let batch = if self.undo.is_some() {
            let mut batch: Batch =
                read(&batch_path)?.ok_or_else(|| Error::UnknownBatch(batch_id.into()))?;
            batch.undone = true;
            batch
        } else {
            Batch {
                entries: entries.clone(),
                undone: false,
            }
        };
        write(&batch_path, &batch)?;

        let response = Response {
            changes: entries.into_iter().map(|(change, _)| change).collect(),
            batch_id: Some(batch_id.into()),
        };
        write(&jobs.join(key(&self.id)), &response)?;
        clear(jobs)?;
        ctx.log(
            Level::Info,
            &format!(
                "{} rename batch {batch_id:?} ({} files)",
                if self.undo.is_some() {
                    "Undid"
                } else {
                    "Applied"
                },
                response.changes.len(),
            ),
        );
        Ok(response)
    }
}

fn relocate(from: &Path, to: &Path, expected: Identity) -> Result<(), Error> {
    if identity(from)? != Some(expected) {
        return Err(Error::Conflict(from.into()));
    }
    // Linux can check for an occupied target in the same operation as the move.
    rustix::fs::renameat_with(
        rustix::fs::CWD,
        from,
        rustix::fs::CWD,
        to,
        rustix::fs::RenameFlags::NOREPLACE,
    )
    .map_err(|error| {
        if error == rustix::io::Errno::EXIST {
            Error::Conflict(to.into())
        } else {
            io::Error::from(error).into()
        }
    })
}

fn clear(jobs: &Path) -> Result<(), Error> {
    let pending = jobs.join(PENDING);
    fs::remove_file(&pending)?;
    sync_parent(&pending)
}

pub(super) fn recover(
    jobs: &Path,
    batches: &Path,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Option<(String, Response)>, Error> {
    let Some(pending) = read::<Pending>(&jobs.join(PENDING))? else {
        return Ok(None);
    };
    let id = pending.id.clone();
    let response = if let Some(response) = read(&jobs.join(key(&id)))? {
        clear(jobs)?;
        Some(response)
    } else {
        pending.finish(jobs, batches, ctx)?
    };
    Ok(response.map(|response| (id, response)))
}

pub(super) fn apply(
    jobs: &Path,
    batches: &Path,
    id: String,
    entries: Vec<(Change, Identity)>,
    undo: Option<String>,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let paths: HashSet<_> = entries
        .iter()
        .flat_map(|(change, _)| [&change.from, &change.to])
        .collect();
    let mut moves = Vec::with_capacity(entries.len());
    for (change, identity) in &entries {
        tick(ctx)?;
        let staged = loop {
            let candidate = temp(&change.from, "bulk-renamer");
            if !paths.contains(&candidate) && !candidate.try_exists()? {
                break candidate;
            }
        };
        moves.push(Move {
            change: change.clone(),
            identity: *identity,
            staged,
        });
    }
    let pending = Pending {
        id,
        undo,
        moves,
        phase: Phase::Stage,
    };
    pending.save(jobs)?;
    pending.finish(jobs, batches, ctx)?.ok_or(Error::Stopped)
}
