use super::*;
use std::io::Write;

fn key(id: &str) -> String {
    let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("job-{hex}")
}

pub(super) fn is_done(name: &str) -> bool {
    name.strip_prefix("job-").is_some_and(|hex| {
        hex.len().is_multiple_of(2) && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn read(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(record) => Ok(Some(record)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

struct Record<'a> {
    key: &'a str,
    target: &'a Path,
    event: Event,
}

impl<'a> Record<'a> {
    fn parse(data: &'a str, jobs: &Path) -> Result<Self, Error> {
        let mut fields = data.splitn(3, '\0');
        let key = fields
            .next()
            .filter(|key| is_done(key))
            .ok_or(Error::InvalidJobRecord)?;
        let target = fields
            .next()
            .map(Path::new)
            .ok_or(Error::InvalidJobRecord)?;
        if !target.is_absolute()
            || target.starts_with(jobs)
            || target.file_name().is_none()
            || target.components().any(|part| part == Component::ParentDir)
        {
            return Err(Error::InvalidJobRecord);
        }
        let event = ical::decode(fields.next().ok_or(Error::InvalidJobRecord)?)?;
        Ok(Self { key, target, event })
    }

    fn stage_path(&self) -> Result<PathBuf, Error> {
        let name = self
            .target
            .file_name()
            .ok_or(Error::InvalidJobRecord)?
            .to_string_lossy();
        let uid = self
            .event
            .uid
            .as_deref()
            .filter(|uid| {
                uid.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-@".contains(&b))
            })
            .ok_or(Error::InvalidJobRecord)?;
        Ok(self.target.with_file_name(format!(".{name}.tmp-{uid}")))
    }

    fn finish(self, jobs: &Path, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
        let staged = self.stage_path()?;
        // Only this rename removes a stage referenced by the journal. On recovery,
        // a missing stage means the calendar has already been replaced.
        match fs::symlink_metadata(&staged) {
            Ok(metadata) if metadata.is_file() => fs::rename(&staged, self.target)?,
            Ok(_) => return Err(Error::InvalidJobRecord),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        sync_parent(self.target)?;
        let done = jobs.join(self.key);
        // The stage and intent can be old after recovery. Start retention now.
        File::options()
            .write(true)
            .open(jobs.join(".pending"))?
            .set_modified(SystemTime::now())?;
        fs::rename(jobs.join(".pending"), &done)?;
        sync_parent(&done)?;
        ctx.progress();
        ctx.log(Level::Info, &format!("Added event {:?}", self.event.title));
        Ok(Response::Added(self.event))
    }
}

pub(super) fn recover(jobs: &Path, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
    if let Some(data) = read(&jobs.join(".pending"))? {
        Record::parse(&data, jobs)?.finish(jobs, ctx)?;
    }
    Ok(())
}

pub(super) fn add(
    jobs: &Path,
    file: &Path,
    title: String,
    start_ms: i64,
    end_ms: Option<i64>,
    place: Option<String>,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let key = key(ctx.job_id());
    if let Some(reply) = read(&jobs.join(&key))? {
        let record = Record::parse(&reply, jobs)?;
        if record.key != key {
            return Err(Error::InvalidJobRecord);
        }
        return Ok(Response::Added(record.event));
    }
    let body = ical::encode(&title, start_ms, end_ms, place.as_deref())?;
    let source = read_calendar(file, ctx)?;
    let updated = ical::append(&source, &body, ctx)?;
    let target = file.to_str().ok_or(Error::InvalidJobRecord)?;
    let data = format!("{key}\0{target}\0{body}");
    let record = Record::parse(&data, jobs)?;
    let staged = record.stage_path()?;
    let parent = file.parent().ok_or(Error::InvalidJobRecord)?;
    fs::create_dir_all(parent)?;
    let mut temp = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&staged)?;
    let result = temp
        .write_all(updated.as_bytes())
        .and_then(|()| temp.sync_all());
    drop(temp);
    if let Err(error) = result {
        let _ = fs::remove_file(staged);
        return Err(error.into());
    }
    sync_parent(&staged)?;
    write_synced(&jobs.join(".pending"), data.as_bytes())?;
    record.finish(jobs, ctx)
}
