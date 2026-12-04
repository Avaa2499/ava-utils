use super::*;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Serialize, Deserialize)]
pub(super) struct History {
    pub next_id: u64,
    pub entries: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
struct Pending<R> {
    temp: String,
    job: String,
    reply: R,
}

pub(super) struct Store {
    data: PathBuf,
    jobs: PathBuf,
    _lock: File,
}

impl Store {
    pub fn open(data: &Path) -> io::Result<Self> {
        let jobs = data.join("jobs");
        fs::create_dir_all(&jobs)?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(jobs.join(".lock"))?;
        lock.lock()?;
        Ok(Self {
            data: data.into(),
            jobs,
            _lock: lock,
        })
    }

    pub fn read(&self) -> Result<History, Error> {
        Ok(
            read_json(&self.data.join("history.json"))?.unwrap_or(History {
                next_id: 1,
                entries: Vec::new(),
            }),
        )
    }

    pub fn reply(&self, job: &str) -> Result<Option<Response>, Error> {
        read_json(&self.jobs.join(job_key(job)))
    }

    pub fn recover(&self, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
        if let Some(pending) = read_json::<Pending<Response>>(&self.jobs.join(".pending"))? {
            self.finish(&pending)?;
            ctx.log(Level::Info, "Recovered a playback history write");
        }
        Ok(())
    }

    pub fn commit(
        &self,
        history: &History,
        job: String,
        reply: &Response,
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<(), Error> {
        let temp = stage(&self.data, "history.json", history)?;
        sync_dir(&self.data)?;
        let pending = Pending { temp, job, reply };
        atomic_write(&self.jobs, ".pending", &pending)?;
        self.finish(&pending)?;
        ctx.log(Level::Info, "Updated playback history");
        Ok(())
    }

    fn finish(&self, pending: &Pending<impl Serialize>) -> Result<(), Error> {
        let suffix = pending.temp.strip_prefix(".history.json.tmp-");
        if !suffix
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
        {
            return Err(
                io::Error::new(io::ErrorKind::InvalidData, "invalid pending history path").into(),
            );
        }

        // The synced journal owns the staged file. A missing stage means the
        // rename already published this snapshot before the previous run ended.
        let target = self.data.join("history.json");
        match fs::rename(self.data.join(&pending.temp), &target) {
            Err(error) if error.kind() == io::ErrorKind::NotFound && target.is_file() => {}
            result => result?,
        }
        sync_dir(&self.data)?;
        atomic_write(&self.jobs, &job_key(&pending.job), &pending.reply)?;
        fs::remove_file(self.jobs.join(".pending"))?;
        sync_dir(&self.jobs)?;
        Ok(())
    }

    pub fn prune(&self, retention: Duration, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
        let now = SystemTime::now();
        for (folder, is_jobs) in [(&self.data, false), (&self.jobs, true)] {
            for entry in fs::read_dir(folder)? {
                check_stop(ctx)?;
                ctx.progress();
                let entry = entry?;
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                let temp = name
                    .strip_prefix('.')
                    .and_then(|name| name.split_once(".tmp-"))
                    .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
                let age = if temp {
                    Duration::from_secs(3_600)
                } else if is_jobs && name.starts_with("job-") {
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
                        ctx.log(Level::Info, &format!("Removed old temp file {name:?}"));
                    }
                }
            }
        }
        Ok(())
    }
}

fn job_key(job: &str) -> String {
    let hex: String = job.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("job-{hex}")
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, Error> {
    match File::open(path) {
        Ok(file) => Ok(Some(serde_json::from_reader(BufReader::new(file))?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

fn stage(folder: &Path, name: &str, value: &impl Serialize) -> Result<String, Error> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = format!(".{name}.tmp-{}-{sequence}", std::process::id());
        let path = folder.join(&temp);
        let file = match File::create_new(&path) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            result => result?,
        };
        let result = (|| {
            let mut writer = BufWriter::new(file);
            serde_json::to_writer(&mut writer, value)?;
            writer.flush()?;
            writer.get_ref().sync_all()?;
            Ok(temp)
        })();
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        return result;
    }
}

fn atomic_write(folder: &Path, name: &str, value: &impl Serialize) -> Result<(), Error> {
    let temp = folder.join(stage(folder, name, value)?);
    if let Err(error) = fs::rename(&temp, folder.join(name)) {
        let _ = fs::remove_file(temp);
        return Err(error.into());
    }
    sync_dir(folder)?;
    Ok(())
}
