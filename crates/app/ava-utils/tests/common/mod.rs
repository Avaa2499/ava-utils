use std::ffi::{c_int, c_long, c_short, c_ulong};
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_ava-utils");

pub fn fresh_home(prefix: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    loop {
        let suffix = NEXT.fetch_add(1, Ordering::Relaxed);
        let home = std::env::temp_dir().join(format!("{prefix}-{}-{suffix}", std::process::id()));
        match fs::create_dir(&home) {
            Ok(()) => return home,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => panic!("create {}: {e}", home.display()),
        }
    }
}

pub fn clean_home(home: &Path, krate: &str) {
    if let Err(error) = stop_servers(home, krate).and_then(|()| fs::remove_dir_all(home)) {
        let message = format!("clean up {}: {error}", home.display());
        if std::thread::panicking() {
            eprintln!("{message}");
        } else {
            panic!("{message}");
        }
    }
}

fn stop_servers(home: &Path, krate: &str) -> io::Result<()> {
    let exe = fs::canonicalize(BIN)?;
    let mut env = b"AU_HOME=".to_vec();
    env.extend_from_slice(home.as_os_str().as_bytes());
    for entry in fs::read_dir("/proc")? {
        let entry = entry?;
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<c_int>() else {
            continue;
        };
        let path = entry.path();
        match fs::read_link(path.join("exe")) {
            Ok(target) if target == exe => {}
            Ok(_) => continue,
            Err(e) if gone(&e) || e.kind() == io::ErrorKind::PermissionDenied => continue,
            Err(e) => return Err(e),
        }
        if let Err(e) = stop_server(pid, &path, &exe, krate, &env)
            && !gone(&e)
        {
            return Err(io::Error::other(format!("process {pid}: {e}")));
        }
    }
    Ok(())
}

fn gone(error: &io::Error) -> bool {
    const ESRCH: i32 = 3;
    error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(ESRCH)
}

// Linux syscall numbers on x86_64 and aarch64.
const PIDFD_OPEN: c_long = 434;
const PIDFD_SEND_SIGNAL: c_long = 424;
const SIGKILL: c_int = 9;
const POLLIN: c_short = 1;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: c_short,
    revents: c_short,
}

unsafe extern "C" {
    fn syscall(number: c_long, ...) -> c_long;
    fn poll(fds: *mut PollFd, count: c_ulong, timeout_ms: c_int) -> c_int;
}

fn stop_server(pid: c_int, path: &Path, exe: &Path, krate: &str, env: &[u8]) -> io::Result<()> {
    // Open the handle before checking ownership. The handle still refers to the original
    // process if it exits and Linux reuses its PID during or after the checks.
    let fd = unsafe { syscall(PIDFD_OPEN, pid, 0u32) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // pidfd_open returned a fresh descriptor owned by this function.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as c_int) };
    if fs::read_link(path.join("exe"))? != exe {
        return Ok(());
    }
    let cmdline = fs::read(path.join("cmdline"))?;
    let mut args = cmdline.split(|&byte| byte == 0).skip(1);
    if args.next() != Some(b"__serve")
        || args.next() != Some(krate.as_bytes())
        || args.next() != Some(b"")
        || args.next().is_some()
        || !fs::read(path.join("environ"))?
            .split(|&byte| byte == 0)
            .any(|var| var == env)
    {
        return Ok(());
    }

    // A null siginfo and zero flags request normal process-directed delivery.
    if unsafe {
        syscall(
            PIDFD_SEND_SIGNAL,
            fd.as_raw_fd(),
            SIGKILL,
            std::ptr::null::<()>(),
            0u32,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut watch = PollFd {
        fd: fd.as_raw_fd(),
        events: POLLIN,
        revents: 0,
    };
    // The pidfd becomes readable on exit, even if the process has not been reaped yet.
    match unsafe { poll(&mut watch, 1, 5_000) } {
        n if n < 0 => Err(io::Error::last_os_error()),
        _ if watch.revents & POLLIN != 0 => Ok(()),
        _ => Err(io::Error::other("server did not exit within 5 seconds")),
    }
}
