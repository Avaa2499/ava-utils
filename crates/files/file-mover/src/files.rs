use super::*;
use rustix::fs::{CWD, Mode, OFlags, RenameFlags, open, renameat_with};
use std::ffi::OsString;
use std::fs::{File, Metadata};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Identity(u64, u64);

impl Identity {
    pub(super) fn at(path: &Path) -> io::Result<Option<Self>> {
        match fs::symlink_metadata(path) {
            Ok(metadata) => Ok(Some(Self::from(&metadata))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl From<&Metadata> for Identity {
    fn from(metadata: &Metadata) -> Self {
        Self(metadata.dev(), metadata.ino())
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Snapshot {
    identity: Identity,
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Snapshot {
    pub(super) fn read(path: &Path) -> io::Result<Self> {
        Self::from_metadata(&fs::symlink_metadata(path)?)
    }

    fn from_metadata(metadata: &Metadata) -> io::Result<Self> {
        if !metadata.is_file() {
            return Err(invalid("expected a regular file"));
        }
        Ok(Self {
            identity: metadata.into(),
            len: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        })
    }

    pub(super) fn len(&self) -> u64 {
        self.len
    }

    fn check(&self, current: Self, path: &Path) -> io::Result<()> {
        if *self == current {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "file changed during job: {}",
                path.display()
            )))
        }
    }

    pub(super) fn check_published(&self, path: &Path) -> io::Result<()> {
        let current = Self::read(path)?;
        // Publication can change ctime even when the copied contents are intact.
        if current.identity == self.identity
            && current.len == self.len
            && current.modified == self.modified
        {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "verified copy changed: {}",
                path.display()
            )))
        }
    }

    pub(super) fn is_at(&self, path: &Path) -> io::Result<bool> {
        Ok(Identity::at(path)? == Some(self.identity))
    }

    pub(super) fn remove(&self, path: &Path) -> io::Result<()> {
        match Self::read(path) {
            Ok(current) => {
                self.check(current, path)?;
                fs::remove_file(path)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        sync_parent(path)
    }
}

pub(super) fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

pub(super) fn sync_parent(path: &Path) -> io::Result<()> {
    sync_dir(path.parent().ok_or_else(|| invalid("path has no parent"))?)
}

pub(super) fn publish(temp: &Path, target: &Path) -> io::Result<()> {
    renameat_with(CWD, temp, CWD, target, RenameFlags::NOREPLACE)?;
    Ok(())
}

pub(super) fn temporary(path: &Path, id: &str) -> PathBuf {
    let mut name = OsString::from(".");
    if let Some(file) = path.file_name() {
        name.push(file);
    }
    name.push(".tmp-");
    name.push(id);
    path.with_file_name(name)
}

pub(super) fn discard(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub(super) fn stage(
    source: &Path,
    expected: &Snapshot,
    temp: &Path,
    ctx: &mut dyn Ctx<Response>,
) -> io::Result<Snapshot> {
    use std::os::unix::fs::OpenOptionsExt;

    // Reject links and avoid blocking if a FIFO replaces the source.
    let mut input = File::from(open(
        source,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let metadata = input.metadata()?;
    expected.check(Snapshot::from_metadata(&metadata)?, source)?;
    let mut output = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(temp)?;
    let mut buffer = vec![0; 128 * 1024];
    let copied = hash(&mut input, Some(&mut output), &mut buffer, ctx)?;
    use std::io::Seek;
    output.rewind()?;
    let actual = hash(&mut output, None, &mut buffer, ctx)?;
    if copied != actual {
        return Err(io::Error::other("copy hash verification failed"));
    }
    expected.check(Snapshot::read(source)?, source)?;
    use std::os::unix::fs::PermissionsExt;
    output.set_permissions(fs::Permissions::from_mode(metadata.mode() & 0o777))?;
    output.set_modified(metadata.modified()?)?;
    output.sync_all()?;
    sync_parent(temp)?;
    Snapshot::from_metadata(&output.metadata()?)
}

fn hash(
    input: &mut File,
    mut output: Option<&mut File>,
    buffer: &mut [u8],
    ctx: &mut dyn Ctx<Response>,
) -> io::Result<blake3::Hash> {
    let mut hasher = blake3::Hasher::new();
    loop {
        if ctx.stopping() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let count = input.read(buffer)?;
        if count == 0 {
            return Ok(hasher.finalize());
        }
        let bytes = &buffer[..count];
        hasher.update(bytes);
        if let Some(output) = output.as_mut() {
            output.write_all(bytes)?;
        }
        ctx.progress();
    }
}

pub(super) fn trash_dirs(root: &Path) -> io::Result<PathBuf> {
    if !root.exists() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root)?;
    }
    for path in [root.to_path_buf(), root.join("files"), root.join("info")] {
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => sync_parent(&path)?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        if !fs::symlink_metadata(&path)?.is_dir() {
            return Err(invalid(format!(
                "expected a trash directory: {}",
                path.display()
            )));
        }
    }
    root.canonicalize()
}

pub(super) fn info_path(root: &Path, name: &std::ffi::OsStr) -> PathBuf {
    let mut name = name.to_os_string();
    name.push(".trashinfo");
    root.join("info").join(name)
}

pub(super) fn trash_info(path: &Path) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::new();
    for byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(byte) {
            encoded.push(char::from(*byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    let date = jiff::ZonedDateTime::now().strftime("%Y-%m-%dT%H:%M:%S");
    format!("[Trash Info]\nPath={encoded}\nDeletionDate={date}\n")
}
