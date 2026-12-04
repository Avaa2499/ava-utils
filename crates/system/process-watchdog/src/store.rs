//! The crate's own files: the state, the job replies, and safe writes.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};

use crate::{Error, Response};

const STATE_FILE: &str = "state.json";
const MAX_JOB_ID: usize = 100;

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct State {
    pub last_at_ms: u64,
    pub seen: Vec<Seen>,
    pub samples: Vec<Sample>,
    pub expected: BTreeSet<String>,
    pub applied: BTreeMap<String, u64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Seen {
    pub pid: u64,
    pub name: String,
    pub start_time_ms: u64,
    pub cpu_time_ms: u64,
    pub at_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Sample {
    pub program: String,
    pub at_ms: u64,
    pub cpu_ms: u64,
    pub byte_ms: u64,
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub(crate) fn load_state(data: &Path) -> Result<State, Error> {
    let path = data.join(STATE_FILE);
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| Error::CorruptState(format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn save_state(data: &Path, state: &State) -> Result<(), Error> {
    let bytes = serde_json::to_vec(state).map_err(|e| Error::CorruptState(e.to_string()))?;
    write_safely(&data.join(STATE_FILE), &bytes)?;
    Ok(())
}

/// Write to `.<name>.tmp-<id>` in the same folder, sync, rename over the target.
pub(crate) fn write_safely(target: &Path, bytes: &[u8]) -> io::Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let folder = target.parent().unwrap_or_else(|| Path::new("."));
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = folder.join(format!(
        ".{name}.tmp-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut file = File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temp, target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
        return result;
    }
    File::open(folder)?.sync_all()
}

pub(crate) fn is_temp(name: &str) -> bool {
    name.starts_with('.') && name.contains(".tmp-")
}

/// Delete temp files older than `age` left in `folder`; log one Info line for each.
pub(crate) fn remove_old_temp(
    folder: &Path,
    age: Duration,
    ctx: &mut dyn Ctx<Response>,
) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_temp(&name) {
            continue;
        }
        let old = entry
            .metadata()?
            .modified()?
            .elapsed()
            .is_ok_and(|elapsed| elapsed >= age);
        if old {
            fs::remove_file(entry.path())?;
            ctx.log(Level::Info, &format!("Removed old temp file {name:?}"));
        }
    }
    Ok(())
}

/// Delete job replies not touched for `retention`.
pub(crate) fn prune_replies(jobs: &Path, retention: Duration) -> io::Result<()> {
    for entry in fs::read_dir(jobs)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".json") || is_temp(&name) {
            continue;
        }
        let old = entry
            .metadata()?
            .modified()?
            .elapsed()
            .is_ok_and(|elapsed| elapsed >= retention);
        if old {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

pub(crate) fn job_key(id: &str) -> Result<String, Error> {
    if id.is_empty() || id.len() > MAX_JOB_ID {
        return Err(Error::InvalidJobId(id.to_string()));
    }
    Ok(id.bytes().map(|b| format!("{b:02x}")).collect())
}

fn reply_path(jobs: &Path, key: &str) -> PathBuf {
    jobs.join(format!("{key}.json"))
}

pub(crate) fn read_reply(jobs: &Path, key: &str) -> Option<Response> {
    serde_json::from_slice(&fs::read(reply_path(jobs, key)).ok()?).ok()
}

pub(crate) fn write_reply(jobs: &Path, key: &str, response: &Response) -> Result<(), Error> {
    let bytes = serde_json::to_vec(response).map_err(|e| Error::CorruptState(e.to_string()))?;
    write_safely(&reply_path(jobs, key), &bytes)?;
    Ok(())
}
