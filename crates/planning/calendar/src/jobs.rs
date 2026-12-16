use super::*;
use std::io::Write;
use std::os::unix::fs::MetadataExt;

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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Identity {
    Missing,
    File {
        dev: u64,
        ino: u64,
        size: u64,
        mtime: i128,
        ctime: i128,
    },
}

impl From<&fs::Metadata> for Identity {
    fn from(metadata: &fs::Metadata) -> Self {
        Self::File {
            dev: metadata.dev(),
            ino: metadata.ino(),
            size: metadata.size(),
            mtime: metadata.mtime() as i128 * 1_000_000_000 + metadata.mtime_nsec() as i128,
            ctime: metadata.ctime() as i128 * 1_000_000_000 + metadata.ctime_nsec() as i128,
        }
    }
}

impl Identity {
    pub(super) fn at(path: &Path) -> io::Result<Self> {
        match fs::symlink_metadata(path) {
            Ok(metadata) => Ok(Self::from(&metadata)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::Missing),
            Err(error) => Err(error),
        }
    }

    pub(super) fn encode(self) -> String {
        match self {
            Self::Missing => String::new(),
            Self::File {
                dev,
                ino,
                size,
                mtime,
                ctime,
            } => format!("{dev} {ino} {size} {mtime} {ctime}"),
        }
    }

    fn decode(value: &str) -> Result<Self, Error> {
        if value.is_empty() {
            return Ok(Self::Missing);
        }
        let mut fields = value.split(' ');
        let mut next = || fields.next().ok_or(Error::InvalidJobRecord);
        let dev = next()?.parse().map_err(|_| Error::InvalidJobRecord)?;
        let ino = next()?.parse().map_err(|_| Error::InvalidJobRecord)?;
        let size = next()?.parse().map_err(|_| Error::InvalidJobRecord)?;
        let mtime = next()?.parse().map_err(|_| Error::InvalidJobRecord)?;
        let ctime = next()?.parse().map_err(|_| Error::InvalidJobRecord)?;
        if fields.next().is_some() {
            return Err(Error::InvalidJobRecord);
        }
        Ok(Self::File {
            dev,
            ino,
            size,
            mtime,
            ctime,
        })
    }
}

pub(super) struct Record<'a> {
    key: &'a str,
    target: &'a Path,
    identity: Option<Identity>,
    event: Event,
}

impl<'a> Record<'a> {
    pub(super) fn parse(data: &'a str, jobs: &Path) -> Result<Self, Error> {
        let mut fields = data.split('\0');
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
        let third = fields.next().ok_or(Error::InvalidJobRecord)?;
        let (identity, event) = match fields.next() {
            Some(event) => (Some(Identity::decode(third)?), event),
            None => (None, third),
        };
        if fields.next().is_some() {
            return Err(Error::InvalidJobRecord);
        }
        let event = ical::decode(event)?;
        Ok(Self {
            key,
            target,
            identity,
            event,
        })
    }

    pub(super) fn stage_path(&self) -> Result<PathBuf, Error> {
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

    pub(super) fn finish(
        self,
        jobs: &Path,
        ctx: &mut dyn Ctx<Response>,
        recovering: bool,
    ) -> Result<Response, Error> {
        let staged = self.stage_path()?;
        // Only this rename removes a stage referenced by the journal. On recovery,
        // a missing stage means the calendar has already been replaced.
        match fs::symlink_metadata(&staged) {
            Ok(metadata) if metadata.is_file() => {
                if !recovering
                    && let Some(expected) = self.identity
                    && Identity::at(self.target)? != expected
                {
                    fs::remove_file(&staged)?;
                    fs::remove_file(jobs.join(".pending"))?;
                    sync_parent(&jobs.join(".pending"))?;
                    return Err(Error::Conflict(self.target.to_path_buf()));
                }
                fs::rename(&staged, self.target)?;
            }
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
        Record::parse(&data, jobs)?.finish(jobs, ctx, true)?;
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
    let (source, identity) = read_calendar(file, ctx)?;
    let updated = ical::append(&source, &body, ctx)?;
    let target = file.to_str().ok_or(Error::InvalidJobRecord)?;
    let data = format!("{key}\0{target}\0{}\0{body}", identity.encode());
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
    record.finish(jobs, ctx, false)
}
