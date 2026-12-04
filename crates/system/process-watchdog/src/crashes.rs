//! Crashes as the system reports them, never guessed from processes vanishing.

use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};

use crate::Response;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crash {
    pub program: String,
    pub pid: Option<u64>,
    pub time_ms: u64,
    /// Where it was seen: `kernel`, `coredump`, `crate` or `systemd`.
    pub source: String,
    /// What happened: `segfault`, `trap`, `oom-kill`, `coredump`, `crash-record` or `unit-failed`.
    pub kind: String,
    pub detail: String,
}

pub(crate) struct Sources {
    pub kernel_log: PathBuf,
    pub boot_time_file: PathBuf,
    pub coredump_dir: PathBuf,
    pub crates_dir: Option<PathBuf>,
    pub systemctl: String,
}

pub(crate) struct Found {
    pub crashes: Vec<Crash>,
    pub warnings: Vec<String>,
}

struct Warn<'a> {
    ctx: &'a mut dyn Ctx<Response>,
    list: Vec<String>,
}

impl Warn<'_> {
    fn add(&mut self, message: String) {
        self.ctx.log(Level::Yellow, &message);
        self.list.push(message);
    }

    /// A missing source is simply not there; anything else is reported.
    fn io(&mut self, what: &str, path: &Path, error: &io::Error) {
        if error.kind() != io::ErrorKind::NotFound {
            self.add(format!("cannot read {what} {}: {error}", path.display()));
        }
    }
}

pub(crate) fn find(ctx: &mut dyn Ctx<Response>, sources: &Sources, since_ms: u64) -> Found {
    let mut warn = Warn {
        ctx,
        list: Vec::new(),
    };
    let mut crashes = Vec::new();
    let boot = read_boot_ms(&sources.boot_time_file);
    kernel(&mut warn, sources, &boot, &mut crashes);
    coredumps(&mut warn, &sources.coredump_dir, &mut crashes);
    crate_records(&mut warn, sources.crates_dir.as_deref(), &mut crashes);
    systemd(&mut warn, sources, &boot, &mut crashes);
    if warn.ctx.stopping() {
        warn.add("stopped early, the crash list may be incomplete".into());
    }
    crashes.retain(|c| c.time_ms >= since_ms);
    crashes.sort_by(|a, b| (a.time_ms, &a.program, &a.kind).cmp(&(b.time_ms, &b.program, &b.kind)));
    Found {
        crashes,
        warnings: warn.list,
    }
}

fn read_boot_ms(path: &Path) -> Result<u64, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    text.lines()
        .find_map(|line| line.strip_prefix("btime "))
        .and_then(|secs| secs.trim().parse::<u64>().ok())
        .and_then(|secs| secs.checked_mul(1000))
        .ok_or_else(|| format!("{}: no btime line", path.display()))
}

fn kernel(warn: &mut Warn, sources: &Sources, boot: &Result<u64, String>, out: &mut Vec<Crash>) {
    let path = &sources.kernel_log;
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(e) => return warn.io("kernel log", path, &e),
    };
    let Ok(boot_ms) = boot else {
        if let Err(reason) = boot {
            warn.add(format!("kernel log skipped, no boot time: {reason}"));
        }
        return;
    };
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        if warn.ctx.stopping() {
            break;
        }
        match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => bytes.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::BrokenPipe
                ) => {}
            Err(e) => {
                warn.io("kernel log", path, &e);
                break;
            }
        }
    }
    for line in String::from_utf8_lossy(&bytes).lines() {
        warn.ctx.progress();
        if let Some(crash) = parse_kernel_line(line, *boot_ms) {
            out.push(crash);
        }
    }
}

fn parse_kernel_line(line: &str, boot_ms: u64) -> Option<Crash> {
    if line.starts_with(' ') {
        return None;
    }
    let (head, message) = line.split_once(';')?;
    let micros: u64 = head.split(',').nth(2)?.parse().ok()?;
    let time_ms = boot_ms.checked_add(micros / 1000)?;
    let (kind, program, pid) = if let Some(at) = message.find("]: segfault at") {
        let (program, pid) = name_and_pid(&message[..at])?;
        ("segfault", program, pid)
    } else if let Some(rest) = message.strip_prefix("traps: ") {
        let (program, pid) = name_and_pid(&rest[..rest.find(']')?])?;
        ("trap", program, pid)
    } else {
        let at = message.find("Killed process ")?;
        let rest = &message[at + "Killed process ".len()..];
        let (pid, rest) = rest.split_once(" (")?;
        (
            "oom-kill",
            rest[..rest.find(')')?].to_string(),
            pid.parse().ok()?,
        )
    };
    Some(Crash {
        program,
        pid: Some(pid),
        time_ms,
        source: "kernel".into(),
        kind: kind.into(),
        detail: message.to_string(),
    })
}

/// `name[1234` → (`name`, 1234)
fn name_and_pid(text: &str) -> Option<(String, u64)> {
    let (name, pid) = text.rsplit_once('[')?;
    let name = name.rsplit(' ').next().unwrap_or(name);
    (!name.is_empty()).then_some(())?;
    Some((name.to_string(), pid.parse().ok()?))
}

fn coredumps(warn: &mut Warn, dir: &Path, out: &mut Vec<Crash>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => return warn.io("core dump folder", dir, &e),
    };
    for entry in entries {
        if warn.ctx.stopping() {
            break;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                warn.io("core dump folder", dir, &e);
                break;
            }
        };
        warn.ctx.progress();
        if let Some(crash) = parse_coredump_name(&entry.file_name().to_string_lossy()) {
            out.push(crash);
        }
    }
}

fn parse_coredump_name(name: &str) -> Option<Crash> {
    let mut stem = name;
    for ext in [".zst", ".lz4", ".xz"] {
        stem = stem.strip_suffix(ext).unwrap_or(stem);
    }
    let parts: Vec<&str> = stem.split('.').collect();
    if parts.len() < 6 || parts[0] != "core" {
        return None;
    }
    let n = parts.len();
    let micros: u64 = parts[n - 1].parse().ok()?;
    let pid: u64 = parts[n - 2].parse().ok()?;
    Some(Crash {
        program: parts[1..n - 4].join("."),
        pid: Some(pid),
        time_ms: micros / 1000,
        source: "coredump".into(),
        kind: "coredump".into(),
        detail: name.to_string(),
    })
}

fn crate_records(warn: &mut Warn, dir: Option<&Path>, out: &mut Vec<Crash>) {
    let Some(dir) = dir else {
        warn.add("crate crash records skipped: the install folder is unknown".into());
        return;
    };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => return warn.io("crates folder", dir, &e),
    };
    let mut names: Vec<_> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for name in names {
        if warn.ctx.stopping() {
            break;
        }
        warn.ctx.progress();
        let file = dir.join(&name).join("run").join("crashes");
        let text = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) => {
                warn.io("crash record", &file, &e);
                continue;
            }
        };
        for time_ms in text.lines().filter_map(|l| l.trim().parse::<u64>().ok()) {
            out.push(Crash {
                program: name.clone(),
                pid: None,
                time_ms,
                source: "crate".into(),
                kind: "crash-record".into(),
                detail: format!("{name} crashed and was restarted"),
            });
        }
    }
}

fn systemd(warn: &mut Warn, sources: &Sources, boot: &Result<u64, String>, out: &mut Vec<Crash>) {
    let tool = &sources.systemctl;
    let listed = match Command::new(tool)
        .args([
            "list-units",
            "--failed",
            "--plain",
            "--no-legend",
            "--no-pager",
        ])
        .output()
    {
        Ok(output) if output.status.success() => output,
        Ok(output) => {
            return warn.add(format!("{tool} list-units failed: {}", output.status));
        }
        Err(e) => return warn.io("systemctl", Path::new(tool), &e),
    };
    let text = String::from_utf8_lossy(&listed.stdout).into_owned();
    let units: Vec<&str> = text
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    if units.is_empty() {
        return;
    }
    let Ok(boot_ms) = boot else {
        if let Err(reason) = boot {
            warn.add(format!("failed units skipped, no boot time: {reason}"));
        }
        return;
    };
    for unit in units {
        if warn.ctx.stopping() {
            break;
        }
        warn.ctx.progress();
        let shown = Command::new(tool)
            .args([
                "show",
                unit,
                "-p",
                "StateChangeTimestampMonotonic",
                "--value",
            ])
            .output();
        let micros = match shown {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<u64>()
                .ok(),
            _ => None,
        };
        match micros {
            Some(micros) if micros > 0 => out.push(Crash {
                program: unit.strip_suffix(".service").unwrap_or(unit).to_string(),
                pid: None,
                time_ms: boot_ms.saturating_add(micros / 1000),
                source: "systemd".into(),
                kind: "unit-failed".into(),
                detail: format!("unit {unit} is in the failed state"),
            }),
            _ => warn.add(format!("no failure time for unit {unit}")),
        }
    }
}
