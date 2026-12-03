//! Where a crate keeps its socket and locks, and the start procedure that uses the two locks.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::thread::sleep;
use std::time::{Duration, Instant};

/// The longest socket path a Unix socket takes (108 bytes with the closing NUL).
const MAX_SOCKET_PATH: usize = 107;

const POLL: Duration = Duration::from_millis(50);

/// How long a start waits for the new crate.
pub const START_TIMEOUT: Duration = Duration::from_secs(10);

/// The install folder: the folder holding the program file.
///
/// The environment variable `AU_HOME` overrides it. That is for tests and development only.
pub fn install_dir() -> io::Result<PathBuf> {
    if let Some(home) = std::env::var_os("AU_HOME") {
        return Ok(PathBuf::from(home));
    }
    let exe = std::env::current_exe()?;
    exe.parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "program file has no parent folder"))
}

/// A crate's folder and the files in its `run/` folder.
#[derive(Debug, Clone)]
pub struct CratePaths {
    pub crate_dir: PathBuf,
    pub run_dir: PathBuf,
    pub socket: PathBuf,
    pub alive_lock: PathBuf,
    pub restart_lock: PathBuf,
    pub pid_file: PathBuf,
}

impl CratePaths {
    /// The paths of `name` inside `install`. Fails if the socket path is too long.
    pub fn new(install: &Path, name: &str) -> Result<Self, String> {
        let crate_dir = install.join(name);
        let run_dir = crate_dir.join("run");
        let socket = run_dir.join("socket");
        let length = socket.as_os_str().len();
        if length > MAX_SOCKET_PATH {
            return Err(format!(
                "socket path {} is {length} bytes, over the {MAX_SOCKET_PATH} byte limit; install ava-utils in a folder with a shorter path",
                socket.display()
            ));
        }
        Ok(Self {
            alive_lock: run_dir.join("alive.lock"),
            restart_lock: run_dir.join("restart.lock"),
            pid_file: run_dir.join("pid"),
            crate_dir,
            run_dir,
            socket,
        })
    }
}

fn open_lock_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

/// Take the alive lock. The running crate holds the returned file for as long as it lives.
/// Retries for a moment, because a starter may be probing the lock.
pub fn take_alive_lock(paths: &CratePaths) -> Result<File, String> {
    fs::create_dir_all(&paths.run_dir).map_err(|e| format!("create run folder: {e}"))?;
    let file = open_lock_file(&paths.alive_lock).map_err(|e| format!("open alive lock: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                sleep(Duration::from_millis(10));
            }
            Err(TryLockError::WouldBlock) => return Err("crate is already running".into()),
            Err(TryLockError::Error(e)) => return Err(format!("alive lock: {e}")),
        }
    }
}

/// Wait until the crate's socket accepts a connection.
fn wait_for_socket(paths: &CratePaths, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        if UnixStream::connect(&paths.socket).is_ok() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "timed out waiting for {} to start",
                paths.socket.display()
            ));
        }
        sleep(POLL);
    }
}

/// What the start procedure did.
#[derive(Debug, PartialEq, Eq)]
pub enum Started {
    /// The crate was already alive.
    AlreadyAlive,
    /// Someone else was starting it; its socket answered.
    StartedByOther,
    /// We started it.
    Spawned,
}

/// Make sure the crate runs, with the two locks:
///
/// 1. Try the restart lock. Taken: someone is already starting it, wait for its socket.
/// 2. Got it: try the alive lock. Taken: the crate is alive. Let go and stop.
/// 3. Alive lock free: the crate is dead. Let go of the alive lock, start the crate, and wait
///    until the new crate holds its alive lock.
/// 4. Only then let go of the restart lock.
pub fn ensure_running(
    paths: &CratePaths,
    spawn: &dyn Fn() -> io::Result<Child>,
) -> Result<Started, String> {
    ensure_running_within(paths, spawn, START_TIMEOUT)
}

pub fn ensure_running_within(
    paths: &CratePaths,
    spawn: &dyn Fn() -> io::Result<Child>,
    timeout: Duration,
) -> Result<Started, String> {
    fs::create_dir_all(&paths.run_dir).map_err(|e| format!("create run folder: {e}"))?;
    let restart = open_lock_file(&paths.restart_lock).map_err(|e| format!("restart lock: {e}"))?;
    match restart.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            wait_for_socket(paths, timeout)?;
            return Ok(Started::StartedByOther);
        }
        Err(TryLockError::Error(e)) => return Err(format!("restart lock: {e}")),
    }

    let alive = open_lock_file(&paths.alive_lock).map_err(|e| format!("alive lock: {e}"))?;
    match alive.try_lock() {
        Ok(()) => {
            alive.unlock().map_err(|e| format!("alive lock: {e}"))?;
            drop(alive);
        }
        Err(TryLockError::WouldBlock) => {
            let _ = restart.unlock();
            return Ok(Started::AlreadyAlive);
        }
        Err(TryLockError::Error(e)) => return Err(format!("alive lock: {e}")),
    }

    let mut child = spawn().map_err(|e| format!("start crate: {e}"))?;
    let deadline = Instant::now() + timeout;
    let probe = open_lock_file(&paths.alive_lock).map_err(|e| format!("alive lock: {e}"))?;
    loop {
        match probe.try_lock() {
            Ok(()) => {
                probe.unlock().map_err(|e| format!("alive lock: {e}"))?;
            }
            Err(TryLockError::WouldBlock) => break,
            Err(TryLockError::Error(e)) => return Err(format!("alive lock: {e}")),
        }
        if let Some(status) = child.try_wait().map_err(|e| format!("wait: {e}"))? {
            return Err(format!("crate exited while starting: {status}"));
        }
        if Instant::now() >= deadline {
            return Err("timed out waiting for the crate to take its alive lock".into());
        }
        sleep(POLL);
    }
    let _ = restart.unlock();
    Ok(Started::Spawned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn scratch(name: &str) -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "au-lock-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn no_spawn() -> io::Result<Child> {
        panic!("must not start the crate");
    }

    #[test]
    fn long_socket_path_refused() {
        let install = PathBuf::from(format!("/{}", "a".repeat(120)));
        let error = CratePaths::new(&install, "notes").unwrap_err();
        assert!(error.contains("byte limit"));
        assert!(CratePaths::new(Path::new("/tmp/x"), "notes").is_ok());
    }

    #[test]
    fn alive_lock_held_means_not_started() {
        let dir = scratch("alive");
        let paths = CratePaths::new(&dir, "notes").unwrap();
        let _alive = take_alive_lock(&paths).unwrap();
        let started = ensure_running(&paths, &no_spawn).unwrap();
        assert_eq!(started, Started::AlreadyAlive);
        // The restart lock was let go again.
        let restart = open_lock_file(&paths.restart_lock).unwrap();
        assert!(restart.try_lock().is_ok());
    }

    #[test]
    fn restart_lock_held_means_not_started() {
        let dir = scratch("restart");
        let paths = CratePaths::new(&dir, "notes").unwrap();
        fs::create_dir_all(&paths.run_dir).unwrap();
        let restart = open_lock_file(&paths.restart_lock).unwrap();
        restart.try_lock().unwrap();
        let error = ensure_running_within(&paths, &no_spawn, Duration::from_millis(200));
        assert!(error.unwrap_err().contains("timed out"));
    }

    #[test]
    fn restart_lock_held_but_socket_answers() {
        let dir = scratch("socket");
        let paths = CratePaths::new(&dir, "notes").unwrap();
        fs::create_dir_all(&paths.run_dir).unwrap();
        let restart = open_lock_file(&paths.restart_lock).unwrap();
        restart.try_lock().unwrap();
        let _listener = std::os::unix::net::UnixListener::bind(&paths.socket).unwrap();
        let started = ensure_running_within(&paths, &no_spawn, Duration::from_secs(1)).unwrap();
        assert_eq!(started, Started::StartedByOther);
    }

    #[test]
    fn second_alive_lock_refused() {
        let dir = scratch("twice");
        let paths = CratePaths::new(&dir, "notes").unwrap();
        let _first = take_alive_lock(&paths).unwrap();
        assert!(take_alive_lock(&paths).is_err());
    }

    #[test]
    fn dead_crate_is_spawned_and_waited_for() {
        let dir = scratch("spawn");
        let paths = CratePaths::new(&dir, "notes").unwrap();
        // A child that holds the alive lock itself would need a real crate; here the
        // spawned process just sleeps, and the test takes the lock when asked to spawn.
        let held = std::cell::RefCell::new(None);
        let spawn = || {
            let file = take_alive_lock(&paths).unwrap();
            *held.borrow_mut() = Some(file);
            std::process::Command::new("true").spawn()
        };
        let started = ensure_running(&paths, &spawn).unwrap();
        assert_eq!(started, Started::Spawned);
    }
}
