//! Lists the running programs.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! Input: a [`Request`] (where /proc lives, and optionally a passwd file to turn
//! user ids into names). Output: a [`ProcessList`], read from /proc once per call.
//!
//! CPU use needs two moments in time. One listing gives each program's total CPU
//! time and its average use since it started; [`cpu_usage_between`] turns two
//! listings (taken by whoever asks, at times they choose) into use over that gap.
//! This crate never samples in the background.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Clock ticks per second used by /proc for CPU times (`USER_HZ`).
///
/// The kernel fixes this at 100 for user space on every mainstream architecture.
pub const DEFAULT_TICKS_PER_SECOND: u64 = 100;

/// What to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The root of the proc filesystem, normally `/proc`.
    pub proc_root: PathBuf,
    /// A passwd file used to turn user ids into names, normally `/etc/passwd`.
    /// `None` leaves every [`Owner::name`] empty.
    pub passwd_path: Option<PathBuf>,
    /// Clock ticks per second for CPU times in /proc, normally [`DEFAULT_TICKS_PER_SECOND`].
    pub ticks_per_second: u64,
}

impl Request {
    /// A request for the real machine: `/proc` and `/etc/passwd`.
    pub fn system() -> Self {
        Self {
            proc_root: PathBuf::from("/proc"),
            passwd_path: Some(PathBuf::from("/etc/passwd")),
            ticks_per_second: DEFAULT_TICKS_PER_SECOND,
        }
    }
}

/// Everything that was running at one moment.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessList {
    /// Seconds since boot when the list was read (from `/proc/uptime`).
    pub uptime_seconds: f64,
    /// Boot time as Unix seconds (from `btime` in `/proc/stat`).
    pub boot_time_unix: u64,
    /// The programs, sorted by pid.
    pub processes: Vec<Process>,
}

/// One running program.
#[derive(Debug, Clone, PartialEq)]
pub struct Process {
    pub pid: u32,
    /// Parent pid (0 for the kernel's own roots).
    pub parent_pid: u32,
    /// Short name from the kernel (`comm`, at most 15 bytes).
    pub name: String,
    /// Full command line, one entry per argument. Empty for kernel threads,
    /// zombies, or when it could not be read.
    pub command_line: Vec<String>,
    /// Kernel state letter, e.g. `R` running, `S` sleeping, `Z` zombie.
    pub state: char,
    /// Who runs it. `None` if `/proc/<pid>/status` could not be read.
    pub owner: Option<Owner>,
    /// Total CPU time used so far (user + system), in milliseconds.
    pub cpu_time_ms: u64,
    /// Average CPU use since the program started, in percent of one core.
    /// Can go above 100 for programs using more than one core.
    pub cpu_percent_since_start: f64,
    /// Resident memory in bytes. `None` for kernel threads and zombies.
    pub memory_bytes: Option<u64>,
    /// When it started, as Unix seconds (with fractions).
    pub start_time_unix: f64,
    /// When it started, in clock ticks since boot. With the pid it names one
    /// program even after the pid is reused.
    pub start_ticks: u64,
}

/// The user that runs a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    /// Real user id.
    pub uid: u32,
    /// User name from the passwd file, if found.
    pub name: Option<String>,
}

/// Why the list could not be read at all. A single program that cannot be
/// read is skipped, not an error.
#[derive(Debug)]
pub enum Error {
    /// The proc root could not be listed.
    ProcUnreadable { path: PathBuf, source: io::Error },
    /// A whole-system file (`/proc/stat`, `/proc/uptime`) could not be read.
    SystemFileUnreadable { path: PathBuf, source: io::Error },
    /// A whole-system file did not have the expected shape.
    SystemFileMalformed { path: PathBuf, what: &'static str },
    /// `ticks_per_second` was zero.
    ZeroTicksPerSecond,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::ProcUnreadable { path, source } => {
                write!(f, "cannot list {}: {source}", path.display())
            }
            Error::SystemFileUnreadable { path, source } => {
                write!(f, "cannot read {}: {source}", path.display())
            }
            Error::SystemFileMalformed { path, what } => {
                write!(f, "unexpected content in {}: {what}", path.display())
            }
            Error::ZeroTicksPerSecond => write!(f, "ticks_per_second must not be zero"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::ProcUnreadable { source, .. } | Error::SystemFileUnreadable { source, .. } => {
                Some(source)
            }
            _ => None,
        }
    }
}

/// Lists the programs running on this machine (`/proc`, `/etc/passwd`).
pub fn list_system() -> Result<ProcessList, Error> {
    list(&Request::system())
}

/// Lists the programs under `request.proc_root`, reading it once.
pub fn list(request: &Request) -> Result<ProcessList, Error> {
    if request.ticks_per_second == 0 {
        return Err(Error::ZeroTicksPerSecond);
    }
    let root = &request.proc_root;
    let uptime_seconds = read_uptime(&root.join("uptime"))?;
    let boot_time_unix = read_boot_time(&root.join("stat"))?;
    let users = request
        .passwd_path
        .as_deref()
        .map(read_passwd)
        .unwrap_or_default();

    let entries = fs::read_dir(root).map_err(|source| Error::ProcUnreadable {
        path: root.clone(),
        source,
    })?;

    let mut processes = Vec::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        // A program that exits while we read it simply drops out of the list.
        if let Some(p) = read_process(
            &entry.path(),
            pid,
            request.ticks_per_second,
            uptime_seconds,
            boot_time_unix,
            &users,
        ) {
            processes.push(p);
        }
    }
    processes.sort_by_key(|p| p.pid);

    Ok(ProcessList {
        uptime_seconds,
        boot_time_unix,
        processes,
    })
}

/// CPU use of one program between two listings.
#[derive(Debug, Clone, PartialEq)]
pub struct CpuUsage {
    pub pid: u32,
    /// Percent of one core over the gap between the two listings.
    pub percent: f64,
}

/// CPU use of each program present in both listings, over the time between them.
///
/// Programs are matched by pid and start time, so a reused pid is not mixed up
/// with the program that had it before. Returns nothing if `after` is not later
/// than `before`.
pub fn cpu_usage_between(before: &ProcessList, after: &ProcessList) -> Vec<CpuUsage> {
    let elapsed = after.uptime_seconds - before.uptime_seconds;
    if elapsed <= 0.0 {
        return Vec::new();
    }
    let earlier: HashMap<(u32, u64), u64> = before
        .processes
        .iter()
        .map(|p| ((p.pid, p.start_ticks), p.cpu_time_ms))
        .collect();
    after
        .processes
        .iter()
        .filter_map(|p| {
            let prev = earlier.get(&(p.pid, p.start_ticks))?;
            let used_ms = p.cpu_time_ms.saturating_sub(*prev) as f64;
            Some(CpuUsage {
                pid: p.pid,
                percent: used_ms / 10.0 / elapsed,
            })
        })
        .collect()
}

fn read_system_file(path: &Path) -> Result<String, Error> {
    fs::read_to_string(path).map_err(|source| Error::SystemFileUnreadable {
        path: path.to_path_buf(),
        source,
    })
}

fn read_uptime(path: &Path) -> Result<f64, Error> {
    read_system_file(path)?
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .ok_or_else(|| Error::SystemFileMalformed {
            path: path.to_path_buf(),
            what: "no uptime in seconds",
        })
}

fn read_boot_time(path: &Path) -> Result<u64, Error> {
    read_system_file(path)?
        .lines()
        .find_map(|l| l.strip_prefix("btime "))
        .and_then(|s| s.trim().parse::<u64>().ok())
        .ok_or_else(|| Error::SystemFileMalformed {
            path: path.to_path_buf(),
            what: "no btime line",
        })
}

/// Maps uid to user name. A missing or odd passwd file just means no names.
fn read_passwd(path: &Path) -> HashMap<u32, String> {
    let Ok(text) = fs::read_to_string(path) else {
        return HashMap::new();
    };
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut fields = l.split(':');
            let name = fields.next()?;
            let uid = fields.nth(1)?.parse::<u32>().ok()?;
            (!name.is_empty()).then(|| (uid, name.to_string()))
        })
        .collect()
}

/// The fields we need from `/proc/<pid>/stat`.
struct Stat {
    name: String,
    state: char,
    parent_pid: u32,
    cpu_ticks: u64,
    start_ticks: u64,
}

fn parse_stat(text: &str) -> Option<Stat> {
    // The name sits in parentheses and may itself contain spaces or ')',
    // so it ends at the last ')'.
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close < open {
        return None;
    }
    let name = text[open + 1..close].to_string();
    // Fields after the name, numbered from 3 (state) as in proc(5).
    let rest: Vec<&str> = text[close + 1..].split_whitespace().collect();
    let field = |n: usize| rest.get(n - 3).copied();
    let state = field(3)?.chars().next()?;
    let parent_pid = field(4)?.parse().ok()?;
    let utime: u64 = field(14)?.parse().ok()?;
    let stime: u64 = field(15)?.parse().ok()?;
    let start_ticks = field(22)?.parse().ok()?;
    Some(Stat {
        name,
        state,
        parent_pid,
        cpu_ticks: utime.saturating_add(stime),
        start_ticks,
    })
}

/// Real uid and resident memory (bytes) from `/proc/<pid>/status`.
fn parse_status(text: &str) -> (Option<u32>, Option<u64>) {
    let mut uid = None;
    let mut rss = None;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("Uid:") {
            uid = v.split_whitespace().next().and_then(|s| s.parse().ok());
        } else if let Some(v) = line.strip_prefix("VmRSS:") {
            rss = v
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .map(|kb| kb.saturating_mul(1024));
        }
    }
    (uid, rss)
}

fn read_process(
    dir: &Path,
    pid: u32,
    ticks_per_second: u64,
    uptime_seconds: f64,
    boot_time_unix: u64,
    users: &HashMap<u32, String>,
) -> Option<Process> {
    // stat is the one file we cannot do without; if it is gone, so is the program.
    let stat = parse_stat(&fs::read_to_string(dir.join("stat")).ok()?)?;

    let (uid, memory_bytes) = fs::read_to_string(dir.join("status"))
        .map(|t| parse_status(&t))
        .unwrap_or((None, None));
    let owner = uid.map(|uid| Owner {
        uid,
        name: users.get(&uid).cloned(),
    });

    let command_line = fs::read(dir.join("cmdline"))
        .map(|bytes| {
            bytes
                .split(|b| *b == 0)
                .filter(|a| !a.is_empty())
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect()
        })
        .unwrap_or_default();

    let tps = ticks_per_second as f64;
    let cpu_time_ms = stat.cpu_ticks.saturating_mul(1000) / ticks_per_second;
    let started_after_boot = stat.start_ticks as f64 / tps;
    let alive_seconds = uptime_seconds - started_after_boot;
    let cpu_percent_since_start = if alive_seconds > 0.0 {
        (stat.cpu_ticks as f64 / tps) / alive_seconds * 100.0
    } else {
        0.0
    };

    Some(Process {
        pid,
        parent_pid: stat.parent_pid,
        name: stat.name,
        command_line,
        state: stat.state,
        owner,
        cpu_time_ms,
        cpu_percent_since_start,
        memory_bytes,
        start_time_unix: boot_time_unix as f64 + started_after_boot,
        start_ticks: stat.start_ticks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A temp directory removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "process-lister-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }
        fn write(&self, rel: &str, contents: impl AsRef<[u8]>) {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            fs::write(p, contents).expect("write");
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn stat_line(
        pid: u32,
        name: &str,
        state: char,
        ppid: u32,
        ut: u64,
        st: u64,
        start: u64,
    ) -> String {
        // pid (comm) state ppid pgrp session tty tpgid flags minflt cminflt majflt cmajflt
        // utime stime cutime cstime priority nice threads itrealvalue starttime ...
        format!(
            "{pid} ({name}) {state} {ppid} 1 1 0 -1 4194560 100 0 0 0 {ut} {st} 0 0 20 0 1 0 {start} 1000 200 18446744073709551615\n"
        )
    }

    fn fake_proc() -> TempDir {
        let t = TempDir::new();
        t.write("proc/uptime", "1000.00 3900.00\n");
        t.write(
            "proc/stat",
            "cpu  1 2 3 4 5 6 7 0 0 0\nbtime 1700000000\nprocesses 42\n",
        );
        t.write("proc/1/stat", stat_line(1, "init", 'S', 0, 300, 200, 100));
        t.write(
            "proc/1/status",
            "Name:\tinit\nUid:\t0\t0\t0\t0\nVmRSS:\t   2048 kB\n",
        );
        t.write("proc/1/cmdline", b"/sbin/init\0splash\0");
        // A name with spaces and a ')' inside.
        t.write(
            "proc/42/stat",
            stat_line(42, "my (odd) prog", 'R', 1, 5000, 0, 50000),
        );
        t.write(
            "proc/42/status",
            "Uid:\t1000\t1000\t1000\t1000\nVmRSS:\t10 kB\n",
        );
        t.write("proc/42/cmdline", b"prog\0");
        // A kernel thread: no VmRSS, empty cmdline.
        t.write("proc/2/stat", stat_line(2, "kthreadd", 'S', 0, 0, 0, 0));
        t.write("proc/2/status", "Uid:\t0\t0\t0\t0\n");
        t.write("proc/2/cmdline", b"");
        // A program that exited mid-read: the folder is there, stat is not.
        fs::create_dir_all(t.0.join("proc/77")).expect("mkdir");
        // Not a pid.
        fs::create_dir_all(t.0.join("proc/self_not_pid")).expect("mkdir");
        t.write(
            "passwd",
            "# comment\nroot:x:0:0:root:/root:/bin/sh\nava:x:1000:1000::/home/ava:/bin/sh\n",
        );
        t
    }

    fn request(t: &TempDir) -> Request {
        Request {
            proc_root: t.0.join("proc"),
            passwd_path: Some(t.0.join("passwd")),
            ticks_per_second: 100,
        }
    }

    #[test]
    fn lists_fake_processes() {
        let t = fake_proc();
        let list = list(&request(&t)).expect("list");
        assert_eq!(list.boot_time_unix, 1_700_000_000);
        assert_eq!(list.uptime_seconds, 1000.0);
        let pids: Vec<u32> = list.processes.iter().map(|p| p.pid).collect();
        assert_eq!(pids, vec![1, 2, 42]);

        let init = &list.processes[0];
        assert_eq!(init.name, "init");
        assert_eq!(init.state, 'S');
        assert_eq!(init.parent_pid, 0);
        assert_eq!(init.command_line, vec!["/sbin/init", "splash"]);
        assert_eq!(
            init.owner,
            Some(Owner {
                uid: 0,
                name: Some("root".into())
            })
        );
        assert_eq!(init.cpu_time_ms, 5000);
        assert_eq!(init.memory_bytes, Some(2048 * 1024));
        assert_eq!(init.start_ticks, 100);
        assert_eq!(init.start_time_unix, 1_700_000_001.0);
        // 5 s of CPU over 999 s alive.
        assert!((init.cpu_percent_since_start - 500.0 / 999.0).abs() < 1e-9);

        let kthread = &list.processes[1];
        assert!(kthread.command_line.is_empty());
        assert_eq!(kthread.memory_bytes, None);

        let odd = &list.processes[2];
        assert_eq!(odd.name, "my (odd) prog");
        assert_eq!(odd.state, 'R');
        assert_eq!(
            odd.owner,
            Some(Owner {
                uid: 1000,
                name: Some("ava".into())
            })
        );
        // Started at 500 s, 50 s of CPU over 500 s alive.
        assert!((odd.cpu_percent_since_start - 10.0).abs() < 1e-9);
    }

    #[test]
    fn missing_status_and_passwd_are_not_errors() {
        let t = fake_proc();
        fs::remove_file(t.0.join("proc/42/status")).expect("rm");
        let mut req = request(&t);
        req.passwd_path = Some(t.0.join("no-such-passwd"));
        let list = list(&req).expect("list");
        let odd = list.processes.iter().find(|p| p.pid == 42).expect("42");
        assert_eq!(odd.owner, None);
        assert_eq!(odd.memory_bytes, None);
        let init = &list.processes[0];
        assert_eq!(init.owner, Some(Owner { uid: 0, name: None }));
    }

    #[test]
    fn garbage_stat_skips_only_that_process() {
        let t = fake_proc();
        t.write("proc/42/stat", "nonsense");
        let list = list(&request(&t)).expect("list");
        assert_eq!(list.processes.len(), 2);
    }

    #[test]
    fn missing_proc_root_is_an_error() {
        let t = TempDir::new();
        let req = Request {
            proc_root: t.0.join("nope"),
            passwd_path: None,
            ticks_per_second: 100,
        };
        assert!(matches!(
            list(&req),
            Err(Error::SystemFileUnreadable { .. })
        ));
    }

    #[test]
    fn malformed_stat_file_is_an_error() {
        let t = fake_proc();
        t.write("proc/stat", "cpu 1 2 3\n");
        assert!(matches!(
            list(&request(&t)),
            Err(Error::SystemFileMalformed {
                what: "no btime line",
                ..
            })
        ));
    }

    #[test]
    fn zero_ticks_is_an_error() {
        let t = fake_proc();
        let mut req = request(&t);
        req.ticks_per_second = 0;
        assert!(matches!(list(&req), Err(Error::ZeroTicksPerSecond)));
    }

    #[test]
    fn cpu_usage_between_two_listings() {
        let t = fake_proc();
        let before = list(&request(&t)).expect("before");
        t.write("proc/uptime", "1002.00 3900.00\n");
        // init used 1 s more CPU in 2 s: 50 %.
        t.write("proc/1/stat", stat_line(1, "init", 'S', 0, 400, 200, 100));
        // pid 42 was reused by a new program: no match.
        t.write("proc/42/stat", stat_line(42, "new", 'R', 1, 0, 0, 100100));
        let after = list(&request(&t)).expect("after");
        let usage = cpu_usage_between(&before, &after);
        assert_eq!(
            usage,
            vec![
                CpuUsage {
                    pid: 1,
                    percent: 50.0
                },
                CpuUsage {
                    pid: 2,
                    percent: 0.0
                },
            ]
        );
        assert!(cpu_usage_between(&after, &before).is_empty());
    }

    #[test]
    fn smoke_real_proc() {
        if !Path::new("/proc/self/stat").exists() {
            return;
        }
        let list = list_system().expect("real /proc");
        assert!(list.boot_time_unix > 0);
        let me = std::process::id();
        assert!(list.processes.iter().any(|p| p.pid == me));
    }
}
