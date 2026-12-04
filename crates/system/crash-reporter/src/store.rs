use super::*;
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

type Events = BTreeSet<(u64, Option<u64>)>;

#[derive(Serialize, Deserialize)]
pub(super) struct Record {
    pub report: Report,
    pub events: Events,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    job: String,
    events: Option<Events>,
    reply: Response,
}

pub(super) fn load<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>, Error> {
    match File::open(path) {
        Ok(file) => Ok(Some(serde_json::from_reader(BufReader::new(file))?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

fn write(path: &Path, name: &str, value: &impl Serialize) -> Result<(), Error> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (temp, mut file) = loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = path.join(format!(".{name}.tmp-{}-{sequence}", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
        {
            Ok(file) => break (temp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    };
    let result = (|| {
        serde_json::to_writer_pretty(&mut file, value)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&temp, path.join(name))?;
        sync_dir(path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn is_job(name: &str) -> bool {
    name.strip_prefix("job-")
        .and_then(|s| s.strip_suffix(".json"))
        .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn finish(
    jobs: &Path,
    reports: &Path,
    pending: &Pending,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Error> {
    if !is_job(&pending.job) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid pending job name").into());
    }
    if let Some(events) = &pending.events {
        let report = &pending.reply.report;
        let group = format!("{}.json", key(&[&report.program, &report.kind]));
        #[derive(Serialize)]
        struct Update<'a> {
            report: &'a Report,
            events: &'a Events,
        }
        write(reports, &group, &Update { report, events })?;
        ctx.progress();
    }
    write(jobs, &pending.job, &pending.reply)?;
    fs::remove_file(jobs.join(".pending"))?;
    sync_dir(jobs)?;
    ctx.progress();
    Ok(())
}

pub(super) fn recover(
    jobs: &Path,
    reports: &Path,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Option<String>, Error> {
    let Some(pending): Option<Pending> = load(&jobs.join(".pending"))? else {
        return Ok(None);
    };
    finish(jobs, reports, &pending, ctx)?;
    ctx.log(Level::Info, "Recovered an interrupted crash report job");
    Ok(Some(pending.job))
}

pub(super) fn commit(
    jobs: &Path,
    reports: &Path,
    job: String,
    events: Option<Events>,
    reply: Response,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    if events.is_none() {
        write(jobs, &job, &reply)?;
        ctx.progress();
        return Ok(reply);
    }
    // Keep the complete replacement and reply together until both files are durable.
    let pending = Pending { job, events, reply };
    write(jobs, ".pending", &pending)?;
    finish(jobs, reports, &pending, ctx)?;
    ctx.log(
        Level::Info,
        &format!("Recorded crash of {:?}", pending.reply.report.program),
    );
    Ok(pending.reply)
}

pub(super) fn clean(
    dir: &Path,
    retention: Option<(Duration, &str)>,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => return warn(ctx, warnings, format!("Skipped {}: {error}", dir.display())),
    };
    let now = SystemTime::now();
    for entry in entries {
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        let result = (|| -> io::Result<()> {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let temp = name
                .strip_prefix('.')
                .and_then(|s| s.split_once(".tmp-"))
                .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
            let age = match retention {
                Some((age, protected)) if name != protected && is_job(&name) => age,
                None if temp => Duration::from_secs(3600),
                _ => return Ok(()),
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
                        &format!("Removed old temp file {:?}", entry.path()),
                    );
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            warn(
                ctx,
                warnings,
                format!("Skipped an entry in {}: {error}", dir.display()),
            );
        }
    }
}
