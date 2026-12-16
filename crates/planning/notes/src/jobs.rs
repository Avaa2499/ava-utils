use super::*;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Identity(u64, u64);

impl From<&Metadata> for Identity {
    fn from(metadata: &Metadata) -> Self {
        Self(metadata.dev(), metadata.ino())
    }
}

impl Identity {
    fn at(path: &Path) -> io::Result<Option<Self>> {
        match fs::symlink_metadata(path) {
            Ok(metadata) => Ok(Some(Self::from(&metadata))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn encode(self) -> String {
        format!("{} {}", self.0, self.1)
    }

    fn decode(bytes: &[u8]) -> Result<Option<Self>, Error> {
        if bytes.is_empty() {
            return Ok(None);
        }
        let (device, inode) = string(bytes)?.split_once(' ').ok_or(Error::InvalidRecord)?;
        Ok(Some(Self(number(device)?, number(inode)?)))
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
            if current != Some(*id) {
                if Identity::at(temp)? != Some(*id) {
                    return Err(Error::Conflict(temp.clone()));
                }
                if let Some(old) = old.filter(|_| target.is_none()) {
                    if current != Some(old) {
                        return Err(Error::Conflict(destination));
                    }
                    fs::rename(temp, &destination)?;
                } else {
                    // A hard link publishes the synced file atomically and fails
                    // if another writer already created the destination.
                    fs::hard_link(temp, &destination)?;
                }
            }
            if Identity::at(temp)? == Some(*id) {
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
