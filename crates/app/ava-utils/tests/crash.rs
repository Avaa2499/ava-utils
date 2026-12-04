//! A crate that dies mid-job is restarted by the visitor, which sends the same job again.
//! The hidden `__crashtest` crate kills its process the first time it sees a job ID.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_ava-utils");

struct Home(PathBuf);

impl Home {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "au-crash-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut child = Command::new(BIN)
            .args(args)
            .env("AU_HOME", &self.0)
            .env("AU_TEST_FAST_BACKOFF", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"y\n").unwrap();
        child.wait_with_output().unwrap()
    }

    fn file(&self, relative: &str) -> String {
        fs::read_to_string(self.0.join("__crashtest").join(relative)).unwrap_or_default()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let pid = self.file("run/pid");
        if !pid.trim().is_empty() {
            let _ = Command::new("kill")
                .args(["-9", pid.trim()])
                .stderr(Stdio::null())
                .status();
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn crashed_crate_is_restarted_and_the_job_is_sent_again() {
    let home = Home::new();
    let output = home.run(&["__crashtest", "crash"]);
    let out = text(&output.stdout);
    let err = text(&output.stderr);
    assert!(output.status.success(), "{out} {err}");
    assert!(out.contains("survived"), "{out}");
    assert_eq!(home.file("run/crashes").lines().count(), 1);
    assert!(home.file("run/crash-note").is_empty(), "note not consumed");
    let log = home.file("logs/__crashtest.log");
    let red = log
        .lines()
        .find(|l| l.contains(" red __crashtest: crashed"))
        .unwrap_or_else(|| panic!("no red crash line in {log}"));
    assert!(red.contains("process gone"), "{red}");
    assert!(log.matches(" started").count() == 2, "{log}");
    assert_eq!(home.file("seen-jobs").lines().count(), 1);
}

#[test]
fn the_pid_changes_after_a_restart() {
    let home = Home::new();
    let output = home.run(&["__crashtest", "crash"]);
    assert!(output.status.success());
    let pids = home.file("pids");
    let pids: Vec<_> = pids.lines().collect();
    assert_eq!(pids.len(), 2);
    assert_ne!(pids[0], pids[1]);
    assert_eq!(home.file("run/pid").trim(), pids[1]);
}

#[test]
fn a_panic_leaves_a_last_red_line_and_is_restarted() {
    let home = Home::new();
    let output = home.run(&["__crashtest", "panic"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let log = home.file("logs/__crashtest.log");
    assert!(
        log.contains(" red __crashtest: panic: crashtest panic"),
        "{log}"
    );
    assert!(log.contains(" red __crashtest: crashed"), "{log}");
}

#[test]
fn the_fifth_crash_in_ten_minutes_is_not_restarted() {
    let home = Home::new();
    let run = home.0.join("__crashtest/run");
    fs::create_dir_all(&run).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let times: String = (1..=4).map(|n| format!("{}\n", now - n * 1000)).collect();
    fs::write(run.join("crashes"), times).unwrap();
    let output = home.run(&["__crashtest", "crash"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        text(&output.stderr).trim(),
        "red: __crashtest crashed 5 times in 10 minutes, not restarted"
    );
    assert_eq!(home.file("run/crashes").lines().count(), 5);
    assert_eq!(
        home.file("logs/__crashtest.log")
            .matches(" started")
            .count(),
        1
    );
}
