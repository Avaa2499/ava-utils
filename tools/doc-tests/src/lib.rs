use std::ffi::{c_char, c_int, c_void};
use std::fs::{self, DirBuilder, File};
use std::io::{self, ErrorKind};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn openpty(
        master: *mut c_int,
        slave: *mut c_int,
        name: *mut c_char,
        termios: *const c_void,
        winsize: *const c_void,
    ) -> c_int;
    fn write(fd: c_int, buffer: *const c_void, count: usize) -> isize;
}

/// An open pseudo-terminal. The slave end is a terminal for any process that reads it.
struct Terminal {
    master: OwnedFd,
    slave: OwnedFd,
}

impl Terminal {
    /// Opens a new pseudo-terminal.
    fn new() -> Self {
        let mut master = 0;
        let mut slave = 0;
        // SAFETY: both pointers refer to live integers and the last three arguments are null.
        if unsafe { openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) }
            != 0
        {
            panic!("Could not open a pseudo-terminal: {}", io::Error::last_os_error());
        }
        // SAFETY: openpty stored two newly opened descriptors that nothing else owns.
        Self {
            master: unsafe { OwnedFd::from_raw_fd(master) },
            slave: unsafe { OwnedFd::from_raw_fd(slave) },
        }
    }

    /// Types the answer, ending it with a newline like the Enter key.
    fn type_answer(&self, answer: &str) {
        let bytes = format!("{answer}\n").into_bytes();
        let mut written = 0;
        while written < bytes.len() {
            // SAFETY: the descriptor is open and the slice is valid for the given length.
            let count = unsafe {
                write(
                    self.master.as_raw_fd(),
                    bytes[written..].as_ptr().cast(),
                    bytes.len() - written,
                )
            };
            if count < 0 {
                panic!("Could not type into the pseudo-terminal: {}", io::Error::last_os_error());
            }
            written += count as usize;
        }
    }
}

/// A temporary AU_HOME directory that is removed on drop.
pub struct Home(PathBuf);

impl Home {
    /// Creates a fresh AU_HOME directory in the system temp directory.
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("doc-tests-{}-{id}", std::process::id()));
            match builder.create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("Could not create {}: {error}", path.display()),
            }
        }
    }

    /// Returns the AU_HOME directory path.
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Runs au with empty standard input and panics if it exceeds 60 seconds.
    pub fn run(&self, args: &[&str]) -> Reply {
        self.run_with_input(args, "")
    }

    /// Runs au with the given standard input and panics if it exceeds 60 seconds.
    pub fn run_with_input(&self, args: &[&str], input: &str) -> Reply {
        let streams = Self::new();
        let stdin = streams.path().join("stdin");
        fs::write(&stdin, input).expect("Could not write au input");
        let stdin = File::open(stdin).expect("Could not open au input");
        self.finish(args, stdin.into(), streams)
    }

    /// Runs au with a pseudo-terminal as standard input, types the answer at its prompt,
    /// and panics if it exceeds 60 seconds.
    pub fn run_with_terminal(&self, args: &[&str], answer: &str) -> Reply {
        let streams = Self::new();
        let terminal = Terminal::new();
        terminal.type_answer(answer);
        let stdin = terminal
            .slave
            .try_clone()
            .expect("Could not share the pseudo-terminal with au");
        self.finish(args, stdin.into(), streams)
    }

    fn finish(&self, args: &[&str], stdin: Stdio, streams: Home) -> Reply {
        let stdout = streams.path().join("stdout");
        let stderr = streams.path().join("stderr");
        let mut child = Command::new(concat!(env!("CARGO_MANIFEST_DIR"), "/bin/au"))
            .args(args)
            .env("AU_HOME", self.path())
            .stdin(stdin)
            .stdout(File::create(&stdout).expect("Could not create au stdout file"))
            .stderr(File::create(&stderr).expect("Could not create au stderr file"))
            .spawn()
            .expect("Could not start bin/au");

        let deadline = Instant::now() + Duration::from_secs(60);
        let status = loop {
            if let Some(status) = child.try_wait().expect("Could not check au exit status") {
                break status;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let _ = child.kill();
                let _ = child.wait();
                panic!("bin/au {args:?} exceeded the 60 second limit");
            }
            thread::sleep(remaining.min(Duration::from_millis(10)));
        };

        Reply {
            code: status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&fs::read(stdout).expect("Could not read au stdout"))
                .into_owned(),
            stderr: String::from_utf8_lossy(&fs::read(stderr).expect("Could not read au stderr"))
                .into_owned(),
        }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.path());
    }
}

/// The exit code and output from one au command.
pub struct Reply {
    /// The exit code, or -1 if the process terminated without one.
    pub code: i32,
    /// Text written to standard output.
    pub stdout: String,
    /// Text written to standard error.
    pub stderr: String,
}

impl Reply {
    /// Returns true if au exited with code zero.
    pub fn ok(&self) -> bool {
        self.code == 0
    }

    /// Parses stdout as one JSON value and shows both streams if parsing fails.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.stdout).unwrap_or_else(|error| {
            panic!(
                "Could not parse au stdout as JSON: {error}\nstdout:\n{}\nstderr:\n{}",
                self.stdout, self.stderr
            )
        })
    }
}
