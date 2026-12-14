use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_ava-utils");

/// A fresh install folder. On drop the crate process is killed by the pid in `run/pid`
/// and the folder is removed.
struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("au-it-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }

    fn pid_file(&self) -> PathBuf {
        self.0.join("notes/run/pid")
    }

    fn pid(&self) -> Option<String> {
        fs::read_to_string(self.pid_file())
            .ok()
            .map(|s| s.trim().to_string())
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(BIN);
        command
            .args(args)
            .env("AU_HOME", &self.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, answer: &str, args: &[&str]) -> Output {
        let mut child = self.command(args).spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(answer.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        if let Some(pid) = self.pid() {
            let _ = Command::new("kill").args(["-9", &pid]).status();
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn files_containing(dir: &Path, needle: &str) -> usize {
    let mut found = 0;
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found += files_containing(&path, needle);
        } else if fs::read_to_string(&path).is_ok_and(|s| s.contains(needle)) {
            found += 1;
        }
    }
    found
}

/// Processes running `__serve notes` whose environment says `AU_HOME=<home>`.
fn serve_processes(home: &Path) -> usize {
    let want = format!("AU_HOME={}", home.display());
    fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter(|entry| {
            let path = entry.path();
            let cmdline = fs::read(path.join("cmdline")).unwrap_or_default();
            let environ = fs::read(path.join("environ")).unwrap_or_default();
            let cmdline = String::from_utf8_lossy(&cmdline).replace('\0', " ");
            cmdline.ends_with("__serve notes ")
                && environ.split(|b| *b == 0).any(|var| var == want.as_bytes())
        })
        .count()
}

#[test]
fn no_means_nothing_sent_nothing_started() {
    let home = Home::new("no");
    let output = home.run("n\n", &["notes", "delete", "shopping"]);
    let out = text(&output.stdout);
    assert_eq!(
        out,
        "crate:     notes\ncommand:   delete\narguments: [\"shopping\"]\nRun? [y/N] Not sent.\n"
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(!home.0.join("notes/run/socket").exists());
    assert!(!home.0.join("notes").exists());
    assert_eq!(serve_processes(&home.0), 0);
}

#[test]
fn empty_answer_is_a_no() {
    let home = Home::new("empty");
    let output = home.run("", &["notes", "delete", "shopping"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stdout).contains("Not sent."));
    assert!(!home.0.join("notes").exists());
}

#[test]
fn ordinary_commands_run_without_input_and_reuse_the_process() {
    let home = Home::new("yes");
    let output = home.run("", &["notes", "create", "shopping", "eggs, milk"]);
    let out = text(&output.stdout);
    assert!(output.status.success(), "{out} {}", text(&output.stderr));
    let reply: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(reply["Created"]["title"], "shopping");
    assert_eq!(files_containing(&home.0.join("notes"), "eggs, milk"), 1);
    let pid = home.pid().expect("pid file");
    assert_eq!(serve_processes(&home.0), 1);

    let output = home.run("", &["notes", "find-by-title", "shop"]);
    let out = text(&output.stdout);
    assert!(output.status.success(), "{out} {}", text(&output.stderr));
    assert!(
        serde_json::from_str::<serde_json::Value>(&out).is_ok(),
        "{out}"
    );
    assert!(out.contains("eggs, milk"), "{out}");
    assert_eq!(home.pid().as_deref(), Some(pid.as_str()));
    assert_eq!(serve_processes(&home.0), 1);
}

#[test]
fn crate_error_goes_to_stderr_with_exit_1() {
    let home = Home::new("err");
    let output = home.run("y\n", &["notes", "delete", "missing"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("does not exist"));
}

#[test]
fn two_visitors_at_once_start_one_crate() {
    let home = Home::new("two");
    let children: Vec<_> = (0..2)
        .map(|i| {
            let title = format!("note{i}");
            let child = home
                .command(&["notes", "create", &title, "body"])
                .stdin(Stdio::null())
                .spawn()
                .unwrap();
            (title, child)
        })
        .collect();
    for (title, child) in children {
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{title}: {} {}",
            text(&output.stdout),
            text(&output.stderr)
        );
    }
    assert_eq!(serve_processes(&home.0), 1);
    assert_eq!(files_containing(&home.0.join("notes"), "body"), 2);
}

#[test]
fn unknown_crate_and_bad_args_exit_2_with_help() {
    let home = Home::new("bad");
    let output = home.run("", &["nope", "x"]);
    assert_eq!(output.status.code(), Some(2));
    let output = home.run("", &["notes", "create", "only-title"]);
    assert_eq!(output.status.code(), Some(2));
    let err = text(&output.stderr);
    assert!(err.contains("create: Save a new note"), "{err}");
    assert!(!home.0.join("notes").exists());
}

#[test]
fn file_mover_delete_refuses_piped_approval() {
    let home = Home::new("file-mover-delete");
    let output = home.run("y\n", &["file-mover", "delete", "--confirm", "/a"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(text(&output.stderr).contains("requires approval at a terminal"));
    assert!(!home.0.join("file-mover").exists());
}
