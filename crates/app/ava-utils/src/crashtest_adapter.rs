//! The hidden `__crashtest` crate: it is not in the crate list and not in any help. Its
//! `crash` command kills its own process (`panic` panics in a thread first) the first time it sees a job ID, and answers the
//! second time. The tests use it to reach a real crash.

use std::fs::{self, OpenOptions};
use std::io::Write;

use au_core::{CrateAdapter, Ctx, RealCtx};
use serde_json::{Value, json};

pub struct CrashTest;

impl CrateAdapter for CrashTest {
    fn name(&self) -> &'static str {
        "__crashtest"
    }

    fn manifest(&self) -> &'static str {
        ""
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        match args {
            [command] if command == "crash" => Ok(json!({"do": "crash"})),
            [command] if command == "panic" => Ok(json!({"do": "panic"})),
            _ => Err("usage: __crashtest crash|panic".into()),
        }
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let pids = Ctx::<()>::data_dir(ctx).join("pids");
        let mut pids = OpenOptions::new()
            .create(true)
            .append(true)
            .open(pids)
            .map_err(|e| e.to_string())?;
        writeln!(pids, "{}", std::process::id()).map_err(|e| e.to_string())?;
        pids.sync_all().map_err(|e| e.to_string())?;
        let job = Ctx::<()>::job_id(ctx).to_string();
        let seen = Ctx::<()>::data_dir(ctx).join("seen-jobs");
        let known = fs::read_to_string(&seen).unwrap_or_default();
        if known.lines().any(|line| line == job) {
            return Ok(json!("survived"));
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&seen)
            .map_err(|e| e.to_string())?;
        writeln!(file, "{job}").map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        match request.get("do").and_then(Value::as_str) {
            Some("panic") => {
                // A panic in the crate's own thread (the hook logs it), then the process dies.
                let _ = std::thread::spawn(|| panic!("crashtest panic")).join();
                kill_self()
            }
            _ => kill_self(),
        }
    }
}

/// Die by SIGKILL (no core dump, no crash-reporter popup), then wait to be gone.
fn kill_self() -> ! {
    let _ = std::process::Command::new("kill")
        .args(["-9", &std::process::id().to_string()])
        .status();
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}
