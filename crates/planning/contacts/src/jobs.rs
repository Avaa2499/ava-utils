use super::*;
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

pub(super) fn key(id: &str) -> String {
    let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("job-{hex}")
}

pub(super) fn is_reply(name: &str) -> bool {
    name.strip_prefix("job-").is_some_and(|hex| {
        hex.len().is_multiple_of(2) && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn read(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn reply(jobs: &Path, key: &str) -> Result<Option<Response>, Error> {
    read(&jobs.join(key))?.as_deref().map(decode).transpose()
}

fn encode(reply: &Response) -> Result<String, Error> {
    let (kind, value) = match &reply.outcome {
        Outcome::Added(contact) => ("add", book::encode(contact)),
        Outcome::Changed(contact) => ("change", book::encode(contact)),
        Outcome::Deleted(uid) => ("delete", uid.clone()),
        Outcome::Found(_) => return Err(Error::InvalidRecord),
    };
    let mut encoded = format!("{kind}\0{value}");
    for problem in &reply.problems {
        encoded.push('\0');
        encoded.push_str(problem);
    }
    Ok(encoded)
}

fn decode(bytes: &[u8]) -> Result<Response, Error> {
    let mut fields = std::str::from_utf8(bytes)
        .map_err(|_| Error::InvalidRecord)?
        .split('\0');
    let kind = fields.next().ok_or(Error::InvalidRecord)?;
    let value = fields.next().ok_or(Error::InvalidRecord)?;
    let outcome = match kind {
        "delete" if !value.is_empty() => Outcome::Deleted(value.into()),
        "add" | "change" => {
            let (cards, problems) = cards::components(&cards::unfold(value), "VCARD");
            let [card] = cards.as_slice() else {
                return Err(Error::InvalidRecord);
            };
            let contact = book::contact(card)
                .filter(|c| c.uid.is_some() && problems.is_empty())
                .ok_or(Error::InvalidRecord)?;
            if kind == "add" {
                Outcome::Added(contact)
            } else {
                Outcome::Changed(contact)
            }
        }
        _ => return Err(Error::InvalidRecord),
    };
    Ok(Response {
        outcome,
        problems: fields.map(str::to_owned).collect(),
    })
}

#[derive(Clone, Copy)]
pub(super) struct Identity {
    device: u64,
    inode: u64,
    details: Option<(u64, i128, i128)>,
}

impl PartialEq for Identity {
    fn eq(&self, other: &Self) -> bool {
        self.device == other.device
            && self.inode == other.inode
            && match (self.details, other.details) {
                (Some(mine), Some(theirs)) => mine == theirs,
                _ => true,
            }
    }
}

impl Eq for Identity {}

impl From<&Metadata> for Identity {
    fn from(metadata: &Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            details: Some((
                metadata.size(),
                nanos(metadata.mtime(), metadata.mtime_nsec()),
                nanos(metadata.ctime(), metadata.ctime_nsec()),
            )),
        }
    }
}

fn nanos(seconds: i64, nanoseconds: i64) -> i128 {
    i128::from(seconds) * 1_000_000_000 + i128::from(nanoseconds)
}

impl Identity {
    fn same_file(&self, other: &Self) -> bool {
        self.device == other.device && self.inode == other.inode
    }

    pub fn at(path: &Path) -> io::Result<Option<Self>> {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() => Ok(Some(Self::from(&meta))),
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a regular file",
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn encode(&self) -> String {
        match self.details {
            Some((size, mtime, ctime)) => {
                format!("{} {} {size} {mtime} {ctime}", self.device, self.inode)
            }
            None => format!("{} {}", self.device, self.inode),
        }
    }

    fn decode(value: &[u8]) -> Result<Self, Error> {
        let text = std::str::from_utf8(value).map_err(|_| Error::InvalidRecord)?;
        let mut fields = text.split(' ');
        let device = fields
            .next()
            .ok_or(Error::InvalidRecord)?
            .parse()
            .map_err(|_| Error::InvalidRecord)?;
        let inode = fields
            .next()
            .ok_or(Error::InvalidRecord)?
            .parse()
            .map_err(|_| Error::InvalidRecord)?;
        let details = match (fields.next(), fields.next(), fields.next()) {
            (None, None, None) => None,
            (Some(size), Some(mtime), Some(ctime)) => {
                let size: u64 = size.parse().map_err(|_| Error::InvalidRecord)?;
                let mtime: i128 = mtime.parse().map_err(|_| Error::InvalidRecord)?;
                let ctime: i128 = ctime.parse().map_err(|_| Error::InvalidRecord)?;
                Some((size, mtime, ctime))
            }
            _ => return Err(Error::InvalidRecord),
        };
        if fields.next().is_some() {
            return Err(Error::InvalidRecord);
        }
        Ok(Self {
            device,
            inode,
            details,
        })
    }
}

fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

fn stage(target: &Path, bytes: &[u8], ctx: &mut dyn Ctx<Response>) -> Result<PathBuf, Error> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = target
        .file_name()
        .ok_or(Error::InvalidRecord)?
        .to_string_lossy();
    loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = target.with_file_name(format!(".{name}.tmp-{}-{id}", std::process::id()));
        let mut file = match OpenOptions::new().create_new(true).write(true).open(&temp) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            result => result?,
        };
        let result = (|| {
            for chunk in bytes.chunks(64 * 1024) {
                check_stop(ctx)?;
                file.write_all(chunk)?;
                ctx.progress();
            }
            file.sync_all()?;
            Ok(())
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(temp);
            return Err(error);
        }
        return Ok(temp);
    }
}

pub(super) fn apply(
    jobs: &Path,
    key: &str,
    target: &Path,
    (bytes, original): (&[u8], Option<Identity>),
    response: &Response,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    if Identity::at(target)? != original {
        return Err(Error::Conflict(target.into()));
    }
    let old = original.map(|id| id.encode()).unwrap_or_default();
    let reply = encode(response)?;
    let temp = stage(target, bytes, ctx)?;
    ctx.progress();
    let id = Identity::at(&temp)?.ok_or(Error::InvalidRecord)?.encode();
    // Publish the journal before the address book changes. Its staged inode lets
    // recovery tell whether the rename already happened.
    let record = [
        key.as_bytes(),
        target.as_os_str().as_bytes(),
        temp.as_os_str().as_bytes(),
        old.as_bytes(),
        id.as_bytes(),
        reply.as_bytes(),
    ]
    .join(&0);
    sync_dir(target.parent().ok_or(Error::InvalidRecord)?)?;
    cards::write_atomic(&jobs.join("pending"), &record)?;
    sync_dir(jobs)?;
    finish(jobs, &record, ctx)
}

pub(super) fn recover(jobs: &Path, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
    let Some(record) = read(&jobs.join("pending"))? else {
        return Ok(());
    };
    match finish(jobs, &record, ctx) {
        Ok(_) => Ok(()),
        Err(error @ (Error::InvalidRecord | Error::Conflict(_))) => {
            ctx.log(
                Level::Red,
                &format!("Cannot finish the pending contacts job: {error}"),
            );
            quarantine(jobs)?;
            Ok(())
        }
        Err(error) => Err(error),
    }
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
    fs::rename(jobs.join("pending"), jobs.join(name))?;
    sync_dir(jobs)
}

pub(super) fn failed_temps(jobs: &Path) -> Result<Vec<PathBuf>, Error> {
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
            Err(error) => return Err(error.into()),
        };
        let fields: Vec<_> = bytes.splitn(6, |byte| *byte == 0).collect();
        if let Some(temp) = fields.get(2).filter(|temp| !temp.is_empty()) {
            paths.push(PathBuf::from(OsStr::from_bytes(temp)));
        }
    }
    Ok(paths)
}

fn finish(jobs: &Path, record: &[u8], ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let fields: Vec<_> = record.splitn(6, |byte| *byte == 0).collect();
    let &[key, target, temp, old, staged, reply] = fields.as_slice() else {
        return Err(Error::InvalidRecord);
    };
    let key = std::str::from_utf8(key)
        .ok()
        .filter(|key| is_reply(key))
        .ok_or(Error::InvalidRecord)?;
    let target = Path::new(OsStr::from_bytes(target));
    let temp = Path::new(OsStr::from_bytes(temp));
    let parent = target.parent().ok_or(Error::InvalidRecord)?;
    let name = target
        .file_name()
        .ok_or(Error::InvalidRecord)?
        .to_string_lossy();
    if !target.is_absolute()
        || target.starts_with(jobs)
        || temp.parent() != Some(parent)
        || !temp
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|temp| is_temp(temp) && temp.starts_with(&format!(".{name}.tmp-")))
    {
        return Err(Error::InvalidRecord);
    }
    let response = decode(reply)?;
    if read(&jobs.join(key))?.is_none() {
        let staged = Identity::decode(staged)?;
        let old = (!old.is_empty())
            .then(|| Identity::decode(old))
            .transpose()?;
        let current = Identity::at(target)?;
        // A rename changes the moved file's ctime, so the staged file is
        // compared by device and inode only.
        if !current
            .as_ref()
            .is_some_and(|current| current.same_file(&staged))
        {
            if current != old
                || !Identity::at(temp)?
                    .as_ref()
                    .is_some_and(|temp| temp.same_file(&staged))
            {
                return Err(Error::Conflict(target.into()));
            }
            fs::rename(temp, target)?;
        }
        sync_dir(parent)?;
        ctx.progress();
        cards::write_atomic(&jobs.join(key), reply)?;
        sync_dir(jobs)?;
        ctx.log(Level::Info, "Saved address book change");
    }
    fs::remove_file(jobs.join("pending"))?;
    sync_dir(jobs)?;
    Ok(response)
}
