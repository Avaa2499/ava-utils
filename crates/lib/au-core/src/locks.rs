//! Where a crate keeps its socket and locks, and the start procedure that uses the two locks.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::serve::answers_hello;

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
    pub crashes_file: PathBuf,
    pub crash_note: PathBuf,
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
            crashes_file: run_dir.join("crashes"),
            crash_note: run_dir.join("crash-note"),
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

    spawn_and_wait(paths, &restart, spawn, timeout)
}

/// Whether a crate is running, as its two locks tell it.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Status {
    /// Its alive lock is held.
    Running,
    /// Someone holds its restart lock and is starting it.
    Starting,
    /// Neither lock is held.
    Stopped,
}

/// Read a crate's status without starting it or creating anything in its folder.
///
/// Follows the start procedure's order: the restart lock first, then the alive lock, so a
/// probe never gets in the way of a start.
pub fn status(paths: &CratePaths) -> Result<Status, String> {
    let open = |path: &Path| match OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    };
    let Some(alive) = open(&paths.alive_lock)? else {
        return Ok(Status::Stopped);
    };
    let restart = open(&paths.restart_lock)?;
    if let Some(restart) = &restart {
        match restart.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(Status::Starting),
            Err(TryLockError::Error(e)) => return Err(format!("restart lock: {e}")),
        }
    }
    let state = match alive.try_lock() {
        Ok(()) => {
            let _ = alive.unlock();
            Status::Stopped
        }
        Err(TryLockError::WouldBlock) => Status::Running,
        Err(TryLockError::Error(e)) => return Err(format!("alive lock: {e}")),
    };
    if let Some(restart) = &restart {
        let _ = restart.unlock();
    }
    Ok(state)
}

/// Steps 3 and 4 of the start procedure: with the restart lock held and the crate dead,
/// start it, wait until it holds its alive lock, then let go of the restart lock.
fn spawn_and_wait(
    paths: &CratePaths,
    restart: &File,
    spawn: &dyn Fn() -> io::Result<Child>,
    timeout: Duration,
) -> Result<Started, String> {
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

/// Crashes older than this are forgotten.
pub const CRASH_WINDOW: Duration = Duration::from_secs(10 * 60);

/// This many crashes inside [`CRASH_WINDOW`] and the crate is not restarted again.
pub const CRASH_LIMIT: usize = 5;

/// The wait before restart number `crashes_in_window` (1, 2, 4, then 8 seconds).
///
/// With the environment variable `AU_TEST_FAST_BACKOFF=1` (set by tests only) the unit is 10 ms
/// instead of one second, so tests do not wait.
pub fn backoff_step(crashes_in_window: usize) -> Duration {
    let fast = std::env::var_os("AU_TEST_FAST_BACKOFF").is_some_and(|v| v == "1");
    backoff_with(
        if fast {
            Duration::from_millis(10)
        } else {
            Duration::from_secs(1)
        },
        crashes_in_window,
    )
}

fn backoff_with(unit: Duration, crashes_in_window: usize) -> Duration {
    unit * (1u32 << crashes_in_window.clamp(1, 4).saturating_sub(1))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The crash times (Unix ms) in `path` that are inside the window ending at `now`.
/// A missing or unreadable file is no crashes; lines that are not numbers are dropped.
pub fn read_crashes(path: &Path, now: u64) -> Vec<u64> {
    let window = CRASH_WINDOW.as_millis() as u64;
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.trim().parse::<u64>().ok())
        .filter(|time| time.saturating_add(window) > now)
        .collect()
}

fn write_crashes(path: &Path, crashes: &[u64]) -> Result<(), String> {
    let text: String = crashes.iter().map(|t| format!("{t}\n")).collect();
    fs::write(path, text).map_err(|e| format!("write crash file: {e}"))
}

fn alive_held(paths: &CratePaths) -> Result<bool, String> {
    let file = open_lock_file(&paths.alive_lock).map_err(|e| format!("alive lock: {e}"))?;
    match file.try_lock() {
        Ok(()) => {
            file.unlock().map_err(|e| format!("alive lock: {e}"))?;
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(format!("alive lock: {e}")),
    }
}

/// True if `/proc` says there is no such process, or it is only a zombie (dead, not yet reaped).
/// Without `/proc` this is never true.
fn process_gone(pid: &str) -> bool {
    let proc = Path::new("/proc");
    if !proc.is_dir() {
        return false;
    }
    match fs::read_to_string(proc.join(pid).join("stat")) {
        Ok(stat) => stat
            .rsplit_once(") ")
            .is_some_and(|(_, rest)| rest.starts_with('Z')),
        Err(_) => true,
    }
}

/// The note the restarted crate logs: when the crash was seen and, if the pid in `run/pid`
/// is gone, "process gone".
fn crash_note_text(paths: &CratePaths, now: u64) -> String {
    let gone = fs::read_to_string(&paths.pid_file)
        .ok()
        .map(|pid| pid.trim().to_string())
        .is_some_and(|pid| {
            // The kernel closes a dying process's files (and frees its locks) a moment
            // before it is a zombie.
            (0..40).any(|_| {
                process_gone(&pid) || {
                    sleep(Duration::from_millis(25));
                    false
                }
            })
        });
    if gone {
        format!("crashed (seen at {now}): process gone")
    } else {
        format!("crashed (seen at {now})")
    }
}

/// A visitor's connection to `name` dropped while it waited for a reply. Get the crate
/// running again, or say why not.
///
/// 1. Alive lock held: if the crate answers hello, return. Otherwise (the lock
///    may be freed late) wait the next backoff step and look again, at most 4 times.
/// 2. Alive lock free: take the restart lock (if taken, someone else is restarting: wait for
///    the socket). Under the lock, add the crash to `run/crashes` (only the last 10 minutes are
///    kept) and write `run/crash-note`.
/// 3. The 5th crash in 10 minutes is not restarted.
/// 4. Otherwise wait the backoff step for this crash and start the crate.
pub fn recover_crashed(
    paths: &CratePaths,
    name: &str,
    spawn: &dyn Fn() -> io::Result<Child>,
) -> Result<(), String> {
    recover_with(paths, name, spawn, &backoff_step)
}

fn recover_with(
    paths: &CratePaths,
    name: &str,
    spawn: &dyn Fn() -> io::Result<Child>,
    backoff: &dyn Fn(usize) -> Duration,
) -> Result<(), String> {
    fs::create_dir_all(&paths.run_dir).map_err(|e| format!("create run folder: {e}"))?;
    let mut waited = 0;
    while alive_held(paths)? {
        let probed_at = Instant::now();
        if answers_hello(paths, POLL) {
            return Ok(());
        }
        if !alive_held(paths)? {
            break;
        }
        if waited == 4 {
            return Err(format!(
                "{name}: connection dropped but the crate still holds its alive lock"
            ));
        }
        waited += 1;
        sleep(backoff(waited).saturating_sub(probed_at.elapsed()));
    }

    let restart = open_lock_file(&paths.restart_lock).map_err(|e| format!("restart lock: {e}"))?;
    match restart.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return wait_for_socket(paths, START_TIMEOUT),
        Err(TryLockError::Error(e)) => return Err(format!("restart lock: {e}")),
    }
    if alive_held(paths)? {
        let _ = restart.unlock();
        return Ok(());
    }

    let now = now_ms();
    let mut crashes = read_crashes(&paths.crashes_file, now);
    crashes.push(now);
    write_crashes(&paths.crashes_file, &crashes)?;
    if crashes.len() >= CRASH_LIMIT {
        let _ = restart.unlock();
        return Err(format!(
            "red: {name} crashed {CRASH_LIMIT} times in 10 minutes, not restarted"
        ));
    }
    fs::write(&paths.crash_note, crash_note_text(paths, now))
        .map_err(|e| format!("write crash note: {e}"))?;
    sleep(backoff(crashes.len()));
    spawn_and_wait(paths, &restart, spawn, START_TIMEOUT).map(|_| ())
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
    fn status_of_a_crate_never_started_is_stopped_and_creates_nothing() {
        let dir = scratch("status-none");
        let paths = CratePaths::new(&dir, "notes").unwrap();
        assert_eq!(status(&paths).unwrap(), Status::Stopped);
        assert!(!paths.crate_dir.exists());
    }

    #[test]
    fn status_follows_the_locks() {
        let dir = scratch("status");
        let paths = CratePaths::new(&dir, "notes").unwrap();
        let alive = take_alive_lock(&paths).unwrap();
        assert_eq!(status(&paths).unwrap(), Status::Running);
        drop(alive);
        assert_eq!(status(&paths).unwrap(), Status::Stopped);

        let restart = open_lock_file(&paths.restart_lock).unwrap();
        restart.try_lock().unwrap();
        assert_eq!(status(&paths).unwrap(), Status::Starting);
        restart.unlock().unwrap();
        assert_eq!(status(&paths).unwrap(), Status::Stopped);
        // The probe let go of both locks.
        assert!(take_alive_lock(&paths).is_ok());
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
    fn backoff_is_1_2_4_8_seconds() {
        let secs = |n| backoff_with(Duration::from_secs(1), n).as_secs();
        assert_eq!(
            [secs(1), secs(2), secs(3), secs(4), secs(9)],
            [1, 2, 4, 8, 8]
        );
    }

    #[test]
    fn crash_file_keeps_only_the_last_ten_minutes() {
        let dir = scratch("crashes");
        let path = dir.join("crashes");
        let now = 10_000_000;
        let window = CRASH_WINDOW.as_millis() as u64;
        fs::write(
            &path,
            format!(
                "{}\nnot a number\n{}\n{}\n",
                now - window - 1,
                now - window + 1,
                now - 5
            ),
        )
        .unwrap();
        assert_eq!(read_crashes(&path, now), vec![now - window + 1, now - 5]);
        assert!(read_crashes(&dir.join("missing"), now).is_empty());
    }

    #[test]
    fn fifth_crash_in_the_window_is_not_restarted() {
        let dir = scratch("cutoff");
        let paths = CratePaths::new(&dir, "notes").unwrap();
        fs::create_dir_all(&paths.run_dir).unwrap();
        let now = now_ms();
        let before = format!("{}\n{}\n{}\n", now - 3000, now - 2000, now - 1000);
        fs::write(&paths.crashes_file, &before).unwrap();
        let fast = |n| backoff_with(Duration::from_millis(1), n);
        let reached = std::cell::Cell::new(false);
        let spawn = || {
            reached.set(true);
            Err(io::Error::other("stop here"))
        };
        let error = recover_with(&paths, "notes", &spawn, &fast).unwrap_err();
        assert!(reached.get() && error.contains("stop here"), "{error}");
        assert_eq!(read_crashes(&paths.crashes_file, now_ms()).len(), 4);
        let error = recover_with(&paths, "notes", &no_spawn, &fast).unwrap_err();
        assert_eq!(
            error,
            "red: notes crashed 5 times in 10 minutes, not restarted"
        );
        assert_eq!(read_crashes(&paths.crashes_file, now_ms()).len(), 5);
    }

    #[test]
    fn a_listener_without_a_hello_reply_does_not_hide_the_fifth_crash() {
        let dir = scratch("dying");
        let paths = CratePaths::new(&dir, "notes").unwrap();
        let alive = take_alive_lock(&paths).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(&paths.socket).unwrap();
        write_crashes(&paths.crashes_file, &[now_ms(); 4]).unwrap();
        // The kernel accepts the probe, but no crate will answer it. Finish the simulated
        // shutdown when recovery first waits for the alive lock to be released.
        let dying = std::cell::RefCell::new(Some((listener, alive)));
        let backoff = |_| {
            drop(dying.borrow_mut().take());
            Duration::ZERO
        };
        let error = recover_with(&paths, "notes", &no_spawn, &backoff).unwrap_err();
        assert_eq!(
            error,
            "red: notes crashed 5 times in 10 minutes, not restarted"
        );
        assert_eq!(read_crashes(&paths.crashes_file, now_ms()).len(), 5);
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
