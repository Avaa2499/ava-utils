use super::*;
use std::io::Write;
use std::time::{Duration, SystemTime};

#[derive(PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Identity {
    device: u64,
    inode: u64,
    size: u64,
    modified_ms: i64,
    modified_sub_ms_ns: i64,
    changed_ms: i64,
    changed_sub_ms_ns: i64,
}

impl From<&Metadata> for Identity {
    fn from(metadata: &Metadata) -> Self {
        // Keep full filesystem precision so a sub-millisecond edit invalidates the cache.
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            size: metadata.len(),
            modified_ms: epoch_ms(metadata.mtime(), metadata.mtime_nsec()),
            modified_sub_ms_ns: metadata.mtime_nsec() % 1_000_000,
            changed_ms: epoch_ms(metadata.ctime(), metadata.ctime_nsec()),
            changed_sub_ms_ns: metadata.ctime_nsec() % 1_000_000,
        }
    }
}

fn epoch_ms(seconds: i64, nanos: i64) -> i64 {
    seconds
        .saturating_mul(1_000)
        .saturating_add(nanos / 1_000_000)
}

#[derive(Serialize, Deserialize)]
struct Record {
    identity: Identity,
    digest: String,
}

pub(super) fn load(
    target: &Path,
    identity: &Identity,
    algorithm: Algorithm,
    ctx: &mut dyn Ctx<Response>,
) -> Option<String> {
    let result = fs::read(target).and_then(|bytes| {
        let record: Record = serde_json::from_slice(&bytes)?;
        if !algorithm.valid_digest(&record.digest) {
            return Err(io::Error::other("invalid cached digest"));
        }
        Ok(record)
    });
    match result {
        Ok(record) => (record.identity == *identity).then(|| record.digest.to_ascii_lowercase()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            ctx.log(
                Level::Yellow,
                &format!("Ignoring cached hash {}: {error}", target.display()),
            );
            None
        }
    }
}

pub(super) fn save(target: &Path, identity: Identity, digest: &str) -> io::Result<()> {
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::other("missing cache file name"))?;
    let folder = target
        .parent()
        .ok_or_else(|| io::Error::other("missing cache folder"))?;
    let mut temp = tempfile::Builder::new()
        .prefix(&format!(".{}.tmp-", name.to_string_lossy()))
        .tempfile_in(folder)?;
    let record = Record {
        identity,
        digest: digest.into(),
    };
    serde_json::to_writer(&mut temp, &record)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    temp.persist(target)?;
    Ok(())
}

pub(super) fn clean(folder: &Path, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
    check_stop(ctx)?;
    let now = SystemTime::now();
    for entry in fs::read_dir(folder)? {
        check_stop(ctx)?;
        let entry = entry?;
        let name = entry.file_name();
        let is_temp = name
            .to_str()
            .and_then(|name| name.strip_prefix('.'))
            .and_then(|name| name.split_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
        if is_temp && entry.file_type()?.is_file() {
            let result = (|| {
                let modified = entry.metadata()?.modified()?;
                if now
                    .duration_since(modified)
                    .is_ok_and(|age| age > Duration::from_secs(3600))
                {
                    fs::remove_file(entry.path())?;
                    ctx.log(
                        Level::Info,
                        &format!("Removed old temp file {}", entry.path().display()),
                    );
                }
                Ok::<(), io::Error>(())
            })();
            match result {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
                _ => {}
            }
        }
        ctx.progress();
    }
    Ok(())
}
