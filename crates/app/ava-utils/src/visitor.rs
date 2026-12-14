//! Sending one job to a crate, shared by every front end of `au` (the terminal and the GUI).

use std::fs::File;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;

use au_core::locks::{CratePaths, ensure_running};
use au_core::serve::{Reply, send_job_restarting};
use au_core::{CrateAdapter, command_help, command_is_permanent, manifest_listener};
use serde_json::Value;

/// A job with parsed arguments.
pub struct Job {
    pub adapter: &'static dyn CrateAdapter,
    pub command: String,
    pub arguments: Vec<String>,
    request: Value,
}

impl Job {
    pub fn is_permanent(&self) -> bool {
        command_is_permanent(self.adapter.manifest(), &self.command)
    }
}

/// Why a command line could not become a job.
#[derive(Debug)]
pub enum PrepareError {
    UnknownCrate,
    BadArguments { error: String, help: String },
}

/// What happened to a job.
#[derive(Debug)]
pub enum Outcome {
    /// The yes was not given: nothing was sent and nothing was started.
    NotApproved,
    Replied(Reply),
}

/// Parse `rest` (command, then arguments) for the crate `adapter`.
pub fn prepare(
    adapter: Option<&'static dyn CrateAdapter>,
    rest: &[String],
) -> Result<Job, PrepareError> {
    let adapter = adapter.ok_or(PrepareError::UnknownCrate)?;
    let request = adapter
        .parse_args(rest)
        .map_err(|error| PrepareError::BadArguments {
            error,
            help: command_help(adapter.manifest(), rest.first().map(String::as_str)),
        })?;
    Ok(Job {
        adapter,
        command: rest.first().cloned().unwrap_or_default(),
        arguments: rest.get(1..).unwrap_or_default().to_vec(),
        request,
    })
}

/// Ask `approve` for permanent commands, then start the crate if needed and send the job.
pub fn run(
    install: &Path,
    visitor: &str,
    job: &Job,
    stop: &AtomicBool,
    approve: &mut dyn FnMut(&Job) -> bool,
    on_result: &mut dyn FnMut(&Value),
    on_warning: &mut dyn FnMut(&str),
) -> Result<Outcome, String> {
    if job.is_permanent() && !approve(job) {
        return Ok(Outcome::NotApproved);
    }
    let name = job.adapter.name();
    let paths = CratePaths::new(install, name)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let spawn = || spawn_crate(&exe, name);
    let silent = manifest_listener(job.adapter.manifest()) && job.adapter.over_time(&job.command);
    ensure_running(&paths, &spawn)?;
    send_job_restarting(
        &paths,
        visitor,
        &job_id()?,
        job.request.clone(),
        silent,
        stop,
        &spawn,
        on_result,
        on_warning,
    )
    .map(Outcome::Replied)
}

/// Start the crate if it isn't running, with the two locks. Sends no job.
pub fn start(install: &Path, adapter: &dyn CrateAdapter) -> Result<(), String> {
    let name = adapter.name();
    let paths = CratePaths::new(install, name)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    ensure_running(&paths, &|| spawn_crate(&exe, name)).map(|_| ())
}

fn spawn_crate(exe: &Path, name: &str) -> std::io::Result<std::process::Child> {
    Command::new(exe)
        .args(["__serve", name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
}

fn job_id() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| format!("job id: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("au-visitor-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn normal_command_skips_approval() {
        let install = std::path::PathBuf::from("a".repeat(108));
        let job = prepare(crate::find("notes"), &args(&["create", "shopping", "eggs"])).unwrap();
        let error = run(
            &install,
            "test",
            &job,
            &AtomicBool::new(false),
            &mut |_| panic!("normal command asked for approval"),
            &mut |_| panic!("no result expected"),
            &mut |_| panic!("no warning expected"),
        )
        .unwrap_err();
        assert!(error.contains("byte limit"), "{error}");
    }

    #[test]
    fn permanent_commands_ask_and_refuse_to_send_on_no() {
        let install = scratch("no");
        for (name, line) in [
            ("contacts", &["delete", "u1"][..]),
            ("file-mover", &["delete", "--confirm", "/a"]),
            ("notes", &["delete", "shopping"]),
            ("playback-log", &["delete", "1"]),
        ] {
            let job = prepare(crate::find(name), &args(line)).unwrap();
            let mut asked = 0;
            let outcome = run(
                &install,
                "test",
                &job,
                &AtomicBool::new(false),
                &mut |job| {
                    asked += 1;
                    assert_eq!(job.adapter.name(), name);
                    assert_eq!(job.command, "delete");
                    assert_eq!(job.arguments, line[1..]);
                    false
                },
                &mut |_| panic!("no result expected"),
                &mut |_| panic!("no warning expected"),
            )
            .unwrap();
            assert_eq!(asked, 1, "{name}");
            assert!(matches!(outcome, Outcome::NotApproved), "{name}");
            assert!(!install.join(name).exists(), "{name}");
        }
    }

    #[test]
    fn gui_delete_requires_the_yes() {
        use gui::Backend;

        let install = scratch("gui");
        let backend = crate::GuiBackend {
            install: install.clone(),
        };
        let line = args(&["delete", "--confirm", "/a"]);
        assert!(backend.check("file-mover", &line).unwrap());
        let error = backend
            .run(
                "file-mover",
                &line,
                false,
                &AtomicBool::new(false),
                &mut |_| panic!("no output expected"),
            )
            .unwrap_err();
        assert_eq!(error, "not sent");
        assert!(!install.join("file-mover").exists());
    }

    #[test]
    fn unknown_crate_and_bad_arguments_are_refused_before_the_yes() {
        assert!(matches!(
            prepare(crate::find("no-such-crate"), &[]),
            Err(PrepareError::UnknownCrate)
        ));
        match prepare(crate::find("notes"), &args(&["create"])) {
            Err(PrepareError::BadArguments { help, .. }) => assert!(!help.is_empty()),
            other => panic!("expected bad arguments, got {:?}", other.map(|j| j.command)),
        }
    }
}
