use super::*;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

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

    fn at(path: &Path) -> io::Result<Option<Self>> {
        match fs::symlink_metadata(path) {
            Ok(metadata) => Ok(Some(Self::from(&metadata))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn encode(self) -> String {
        match self.details {
            Some((size, mtime, ctime)) => {
                format!("{} {} {size} {mtime} {ctime}", self.device, self.inode)
            }
            None => format!("{} {}", self.device, self.inode),
        }
    }

    fn decode(bytes: &[u8]) -> Result<Option<Self>, Error> {
        if bytes.is_empty() {
            return Ok(None);
        }
        let mut fields = string(bytes)?.split(' ');
        let device = number(fields.next().ok_or(Error::InvalidRecord)?)?;
        let inode = number(fields.next().ok_or(Error::InvalidRecord)?)?;
        let details = match (fields.next(), fields.next(), fields.next()) {
            (None, None, None) => None,
            (Some(size), Some(mtime), Some(ctime)) => {
                Some((number(size)?, signed(mtime)?, signed(ctime)?))
            }
            _ => return Err(Error::InvalidRecord),
        };
        if fields.next().is_some() {
            return Err(Error::InvalidRecord);
        }
        Ok(Some(Self {
            device,
            inode,
            details,
        }))
    }
}

pub(super) fn key(id: &str) -> String {
    let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("job-{hex}")
}

pub(super) fn is_reply(name: &str) -> bool {
    name.strip_prefix("job-").is_some_and(|hex| {
        hex.len().is_multiple_of(2) && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn string(bytes: &[u8]) -> Result<&str, Error> {
    std::str::from_utf8(bytes).map_err(|_| Error::InvalidRecord)
}

fn number(value: &str) -> Result<u64, Error> {
    value.parse().map_err(|_| Error::InvalidRecord)
}

fn signed(value: &str) -> Result<i128, Error> {
    value.parse().map_err(|_| Error::InvalidRecord)
}

fn fields<const N: usize>(bytes: &[u8]) -> Result<[&[u8]; N], Error> {
    bytes
        .split(|byte| *byte == 0)
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| Error::InvalidRecord)
}

fn encode_reply(response: &Response) -> Vec<u8> {
    match response {
        Response::Created { title, modified_ms } => format!("create\0{title}\0\0{modified_ms}"),
        Response::Changed { title, modified_ms } => format!("change\0{title}\0\0{modified_ms}"),
        Response::Renamed {
            old_title,
            title,
            modified_ms,
        } => {
            format!("rename\0{title}\0{old_title}\0{modified_ms}")
        }
        Response::Deleted { title } => format!("delete\0{title}\0\0"),
        Response::Found { .. } => String::new(),
    }
    .into_bytes()
}

pub(super) fn reply(jobs: &Path, key: &str) -> Result<Option<Response>, Error> {
    let bytes = match fs::read(jobs.join(key)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let [kind, title, old_title, time] = fields(&bytes)?;
    let title = string(title)?.to_owned();
    let response = match kind {
        b"create" => Response::Created {
            title,
            modified_ms: number(string(time)?)?,
        },
        b"change" => Response::Changed {
            title,
            modified_ms: number(string(time)?)?,
        },
        b"rename" => Response::Renamed {
            old_title: string(old_title)?.into(),
            title,
            modified_ms: number(string(time)?)?,
        },
        b"delete" => Response::Deleted { title },
        _ => return Err(Error::InvalidRecord),
    };
    Ok(Some(response))
}

pub(super) struct Plan {
    pub key: String,
    pub folder: PathBuf,
    pub title: String,
    pub target: Option<String>,
    pub old: Option<Identity>,
}

struct Pending {
    plan: Plan,
    staged: Option<(PathBuf, Identity)>,
    modified_ms: u64,
}

impl Pending {
    // NUL separates fields. Linux paths and validated titles cannot contain it.
    fn encode(&self) -> Vec<u8> {
        let old = self.plan.old.map(Identity::encode).unwrap_or_default();
        let staged = self
            .staged
            .as_ref()
            .map(|(_, id)| id.encode())
            .unwrap_or_default();
        [
            self.plan.key.as_bytes(),
            self.plan.folder.as_os_str().as_bytes(),
            self.plan.title.as_bytes(),
            self.plan.target.as_deref().unwrap_or_default().as_bytes(),
            old.as_bytes(),
            self.staged
                .as_ref()
                .map_or(&[][..], |(path, _)| path.as_os_str().as_bytes()),
            staged.as_bytes(),
            self.modified_ms.to_string().as_bytes(),
        ]
        .join(&0)
    }

    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let [key, folder, title, target, old, temp, staged, time] = fields(bytes)?;
        let key = string(key)?;
        let folder = PathBuf::from(OsStr::from_bytes(folder));
        let title = string(title)?;
        let target = string(target)?;
        let temp = PathBuf::from(OsStr::from_bytes(temp));
        let old = Identity::decode(old)?;
        let staged = Identity::decode(staged)?;
        if !is_reply(key)
            || !folder.is_absolute()
            || validate(title).is_err()
            || (!target.is_empty()
                && (validate(target).is_err() || old.is_none() || staged.is_none()))
            || (staged.is_some()
                && (temp.parent() != Some(&folder)
                    || !temp
                        .file_name()
                        .and_then(OsStr::to_str)
                        .is_some_and(is_temp)))
            || (staged.is_none() && old.is_none())
        {
            return Err(Error::InvalidRecord);
        }
        Ok(Self {
            plan: Plan {
                key: key.into(),
                folder,
                title: title.into(),
                target: (!target.is_empty()).then(|| target.into()),
                old,
            },
            staged: staged.map(|id| (temp, id)),
            modified_ms: number(string(time)?)?,
        })
    }

    fn finish(&self, jobs: &Path, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
        let Plan {
            folder,
            title,
            target,
            key,
            old,
        } = &self.plan;
        if let Some(response) = reply(jobs, key)? {
            // A completed reply can survive a crash before the journal is cleared.
            clear_pending(jobs)?;
            return Ok(response);
        }

        let source = note_path(folder, title);
        let modified_ms = self.modified_ms;
        let (response, message) = if let Some((temp, id)) = &self.staged {
            let destination = note_path(folder, target.as_deref().unwrap_or(title));
            let current = Identity::at(&destination)?;
            // A hard link changes the ctime of the staged file, so the staged
            // identity is compared by file only.
            let current_is_staged = current.is_some_and(|current| current.same_file(id));
            if !current_is_staged {
                let temp_id = Identity::at(temp)?;
                if !temp_id.is_some_and(|temp_id| temp_id.same_file(id)) {
                    return Err(Error::Conflict(temp.clone()));
                }
                if let Some(old) = old.filter(|_| target.is_none()) {
                    if current != Some(old) {
                        return Err(Error::Conflict(destination));
                    }
                    fs::rename(temp, &destination)?;
                } else {
                    if target.is_some() {
                        check_original(&source, *old)?;
                    }
                    // A hard link publishes the synced file atomically and fails
                    // if another writer already created the destination.
                    fs::hard_link(temp, &destination)?;
                }
            }
            let temp_id = Identity::at(temp)?;
            let destination_id = Identity::at(&destination)?;
            if temp_id.is_some_and(|temp_id| {
                temp_id.same_file(id)
                    || destination_id
                        .is_some_and(|destination_id| temp_id.same_file(&destination_id))
            }) {
                fs::remove_file(temp)?;
            }

            if let Some(target) = target {
                remove_original(&source, *old)?;
                (
                    Response::Renamed {
                        old_title: title.clone(),
                        title: target.clone(),
                        modified_ms,
                    },
                    format!("Renamed note {title:?} to {target:?}"),
                )
            } else if old.is_some() {
                (
                    Response::Changed {
                        title: title.clone(),
                        modified_ms,
                    },
                    format!("Changed note {title:?}"),
                )
            } else {
                (
                    Response::Created {
                        title: title.clone(),
                        modified_ms,
                    },
                    format!("Created note {title:?}"),
                )
            }
        } else {
            remove_original(&source, *old)?;
            (
                Response::Deleted {
                    title: title.clone(),
                },
                format!("Deleted note {title:?}"),
            )
        };

        sync_dir(folder)?;
        atomic_write(&jobs.join(key), &encode_reply(&response))?;
        sync_dir(jobs)?;
        ctx.log(Level::Info, &message);
        clear_pending(jobs)?;
        Ok(response)
    }
}

fn check_original(path: &Path, expected: Option<Identity>) -> Result<(), Error> {
    if let Some(current) = Identity::at(path)?
        && Some(current) != expected
    {
        return Err(Error::Conflict(path.into()));
    }
    Ok(())
}

fn remove_original(path: &Path, expected: Option<Identity>) -> Result<(), Error> {
    if let Some(current) = Identity::at(path)? {
        if Some(current) != expected {
            return Err(Error::Conflict(path.into()));
        }
        fs::remove_file(path)?;
    }
    Ok(())
}

fn clear_pending(jobs: &Path) -> io::Result<()> {
    fs::remove_file(jobs.join(".pending"))?;
    sync_dir(jobs)
}

pub(super) fn apply(
    jobs: &Path,
    plan: Plan,
    body: Option<String>,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let mut pending = Pending {
        plan,
        staged: None,
        modified_ms: 0,
    };
    if let Some(body) = body {
        let target = note_path(
            &pending.plan.folder,
            pending
                .plan
                .target
                .as_deref()
                .unwrap_or(&pending.plan.title),
        );
        let (temp, metadata) = stage(&target, body.as_bytes())?;
        pending.staged = Some((temp, Identity::from(&metadata)));
        pending.modified_ms = modified_ms(&metadata)?;
        sync_dir(&pending.plan.folder)?;
    }
    atomic_write(&jobs.join(".pending"), &pending.encode())?;
    sync_dir(jobs)?;
    pending.finish(jobs, ctx)
}

pub(super) fn recover(jobs: &Path, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
    let bytes = match fs::read(jobs.join(".pending")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    match Pending::decode(&bytes).and_then(|pending| pending.finish(jobs, ctx)) {
        Ok(_) => Ok(()),
        Err(error @ (Error::InvalidRecord | Error::Conflict(_))) => {
            ctx.log(
                Level::Red,
                &format!("Cannot finish the pending notes job: {error}"),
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
    fs::rename(jobs.join(".pending"), jobs.join(name))?;
    sync_dir(jobs)
}

pub(super) fn failed_temps(jobs: &Path) -> io::Result<Vec<PathBuf>> {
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
        if let Some(temp) = bytes
            .split(|byte| *byte == 0)
            .nth(5)
            .filter(|temp| !temp.is_empty())
        {
            paths.push(PathBuf::from(OsStr::from_bytes(temp)));
        }
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Scratch;

    fn edit_in_place(path: &Path, body: &str) {
        let mut file = OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path)
            .unwrap();
        file.write_all(body.as_bytes()).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(10))
            .unwrap();
    }

    fn legacy(metadata: &Metadata) -> String {
        format!("{} {}", metadata.dev(), metadata.ino())
    }

    #[test]
    fn an_in_place_edit_fails_the_job_and_keeps_its_content() {
        for body in ["changed!", "a much longer body"] {
            let mut scratch = Scratch::new();
            let folder = scratch.0.data_dir.join("notes");
            fs::create_dir_all(&folder).unwrap();
            let folder = folder.canonicalize().unwrap();
            let jobs = scratch.0.data_dir.join("jobs");
            fs::create_dir_all(&jobs).unwrap();
            let source = note_path(&folder, "First");
            fs::write(&source, "original").unwrap();
            let old = Identity::at(&source).unwrap();
            edit_in_place(&source, body);
            let plan = Plan {
                key: key("change"),
                folder,
                title: "First".into(),
                target: None,
                old,
            };
            assert!(matches!(
                apply(&jobs, plan, Some("notes body".into()), &mut scratch.0),
                Err(Error::Conflict(_))
            ));
            assert_eq!(fs::read_to_string(&source).unwrap(), body);
        }
    }

    #[test]
    fn a_changed_source_is_not_renamed() {
        let mut scratch = Scratch::new();
        let folder = scratch.0.data_dir.join("notes");
        fs::create_dir_all(&folder).unwrap();
        let folder = folder.canonicalize().unwrap();
        let jobs = scratch.0.data_dir.join("jobs");
        fs::create_dir_all(&jobs).unwrap();
        let source = note_path(&folder, "Old");
        let destination = note_path(&folder, "New");
        fs::write(&source, "old body").unwrap();
        let old = Identity::at(&source).unwrap();
        edit_in_place(&source, "other body");
        let (temp, metadata) = stage(&destination, b"new body").unwrap();
        let pending = Pending {
            plan: Plan {
                key: key("rename"),
                folder,
                title: "Old".into(),
                target: Some("New".into()),
                old,
            },
            staged: Some((temp.clone(), Identity::from(&metadata))),
            modified_ms: modified_ms(&metadata).unwrap(),
        };
        assert!(matches!(
            pending.finish(&jobs, &mut scratch.0),
            Err(Error::Conflict(_))
        ));
        assert!(!destination.exists());
        assert_eq!(fs::read_to_string(&source).unwrap(), "other body");
        assert!(temp.exists());
    }

    #[test]
    fn recovers_a_two_field_journal() {
        let mut scratch = Scratch::new();
        let folder = scratch.0.data_dir.join("notes");
        fs::create_dir_all(&folder).unwrap();
        let folder = folder.canonicalize().unwrap();
        let jobs = scratch.0.data_dir.join("jobs");
        fs::create_dir_all(&jobs).unwrap();
        let source = note_path(&folder, "Old");
        let destination = note_path(&folder, "New");
        let temp = folder.join(".New.md.tmp-legacy");
        fs::write(&source, "old body").unwrap();
        fs::write(&temp, "new body").unwrap();
        let old = legacy(&fs::metadata(&source).unwrap());
        let staged = legacy(&fs::metadata(&temp).unwrap());
        let record = [
            key("legacy").as_bytes(),
            folder.as_os_str().as_bytes(),
            b"Old",
            b"New",
            old.as_bytes(),
            temp.as_os_str().as_bytes(),
            staged.as_bytes(),
            b"0",
        ]
        .join(&0);
        atomic_write(&jobs.join(".pending"), &record).unwrap();

        run(
            Request::FindByTitle {
                query: String::new(),
            },
            &mut scratch.0,
        )
        .unwrap();

        assert!(!source.exists());
        assert_eq!(fs::read_to_string(&destination).unwrap(), "new body");
        assert!(!temp.exists());
        assert!(!jobs.join(".pending").exists());
        assert!(jobs.join(key("legacy")).is_file());
    }

    #[test]
    fn recovers_a_rename_after_publishing_the_new_file() {
        let mut scratch = Scratch::new();
        scratch.0.job_id = "create".into();
        run(
            Request::Create {
                title: "Old".into(),
                body: "keep me".into(),
            },
            &mut scratch.0,
        )
        .unwrap();

        let folder = scratch.0.data_dir.join("notes");
        let jobs = scratch.0.data_dir.join("jobs");
        let source = note_path(&folder, "Old");
        let destination = note_path(&folder, "New");
        let (temp, metadata) = stage(&destination, b"keep me").unwrap();
        let pending = Pending {
            plan: Plan {
                key: key("rename"),
                folder,
                title: "Old".into(),
                target: Some("New".into()),
                old: Identity::at(&source).unwrap(),
            },
            staged: Some((temp.clone(), Identity::from(&metadata))),
            modified_ms: modified_ms(&metadata).unwrap(),
        };
        atomic_write(&jobs.join(".pending"), &pending.encode()).unwrap();
        fs::hard_link(&temp, &destination).unwrap();

        scratch.0.job_id = "rename".into();
        let response = run(
            Request::Change {
                title: "Old".into(),
                new_title: Some("New".into()),
                new_body: None,
            },
            &mut scratch.0,
        )
        .unwrap();
        assert_eq!(
            response,
            Response::Renamed {
                old_title: "Old".into(),
                title: "New".into(),
                modified_ms: pending.modified_ms,
            }
        );
        assert_eq!(fs::read_to_string(destination).unwrap(), "keep me");
        assert!(!source.exists());
        assert!(!temp.exists());
        assert!(!jobs.join(".pending").exists());
        assert_eq!(scratch.0.logs.len(), 2);
    }
}
