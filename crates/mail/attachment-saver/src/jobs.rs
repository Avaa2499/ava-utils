use super::*;
use serde::de::DeserializeOwned;

#[derive(Serialize, Deserialize)]
struct Pending {
    receipt: PathBuf,
    temps: Vec<PathBuf>,
    response: Response,
}

pub(super) fn is_digest(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn is_receipt(name: &str) -> bool {
    name.strip_prefix("job-").is_some_and(is_digest)
}

pub(super) fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, Error> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(Error::InvalidRecord),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn write(path: &Path, value: &impl Serialize) -> Result<(), Error> {
    let bytes = serde_json::to_vec(value).map_err(Error::InvalidRecord)?;
    atomic_write(path, &bytes)?;
    Ok(())
}

pub(super) fn apply(
    jobs: &Path,
    receipt: PathBuf,
    mut staged: StagedFiles,
    response: Response,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let pending = Pending {
        receipt,
        temps: staged.paths.clone(),
        response,
    };
    let journal = jobs.join(".pending");
    write(&journal, &pending)?;
    // The journal now owns these files, even if syncing its directory fails.
    staged.paths.clear();
    sync_dir(jobs)?;
    pending.finish(&journal, ctx)
}

pub(super) fn recover(jobs: &Path, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
    let journal = jobs.join(".pending");
    if let Some(pending) = read::<Pending>(&journal)? {
        pending.finish(&journal, ctx)?;
    }
    Ok(())
}

impl Pending {
    fn finish(self, journal: &Path, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
        let jobs = journal
            .parent()
            .ok_or_else(|| Error::Conflict(journal.into()))?;
        if read::<Response>(&self.receipt)?.is_none() {
            for (temp, target) in self.temps.iter().zip(&self.response.files) {
                publish(temp, target)?;
                ctx.progress();
            }
            if let Some(folder) = self.temps.first().and_then(|path| path.parent()) {
                sync_dir(folder)?;
            }
            write(&self.receipt, &self.response)?;
            ctx.log(
                Level::Info,
                &format!("Saved {} attachments", self.response.files.len()),
            );
        }
        // Keep the staged inodes until the durable reply can prove the job finished.
        sync_dir(jobs)?;
        for temp in self.temps {
            match fs::remove_file(temp) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        fs::remove_file(journal)?;
        sync_dir(jobs)?;
        Ok(self.response)
    }
}

fn publish(temp: &Path, target: &Path) -> Result<(), Error> {
    // A hard link publishes a complete file without replacing an existing path.
    match fs::hard_link(temp, target) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let staged = fs::symlink_metadata(temp)?;
            let current = fs::symlink_metadata(target)?;
            if staged.dev() == current.dev() && staged.ino() == current.ino() {
                Ok(())
            } else {
                Err(Error::Conflict(target.into()))
            }
        }
        Err(error) => Err(error.into()),
    }
}
