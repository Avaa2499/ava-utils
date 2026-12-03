use crate::Process;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::num::NonZeroU64;
use std::path::Path;

pub(super) fn boot_time_ms(path: &Path) -> io::Result<u64> {
    let stat = fs::read_to_string(path)?;
    let seconds = stat
        .lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find_map(|(key, value)| (key == "btime").then_some(value.trim()));
    number(seconds, "boot time")?
        .checked_mul(1_000)
        .ok_or_else(|| invalid("boot time is too large"))
}

pub(super) fn process(
    folder: &Path,
    pid: u64,
    boot_ms: u64,
    ticks: NonZeroU64,
    owners: &HashMap<u64, String>,
) -> io::Result<Process> {
    let stat = read(folder, "stat")?;
    let (stat_pid, fields) = stat
        .split_once(" (")
        .ok_or_else(|| invalid("missing process name"))?;
    let (name, fields) = fields
        .rsplit_once(") ")
        .ok_or_else(|| invalid("missing process state"))?;
    if number(Some(stat_pid), "PID")? != pid {
        return Err(invalid("PID does not match directory"));
    }

    // The suffix starts at field 3 (state). CPU times are fields 14 and 15.
    let mut fields = fields.split_ascii_whitespace();
    let user_ticks = number(fields.nth(11), "user CPU time")?;
    let system_ticks = number(fields.next(), "system CPU time")?;
    let start_ticks = number(fields.nth(6), "process start time")?;
    let cpu_time_ms = to_ms(u128::from(user_ticks) + u128::from(system_ticks), ticks)?;
    let start_time_ms = boot_ms
        .checked_add(to_ms(u128::from(start_ticks), ticks)?)
        .ok_or_else(|| invalid("process start time is too large"))?;

    let status = read(folder, "status")?;
    let mut uid = None;
    let mut resident_memory_bytes = 0;
    for line in status.lines() {
        if let Some(value) = line.strip_prefix("Uid:") {
            uid = Some(number(value.split_ascii_whitespace().next(), "real UID")?);
        }
        // Kernel threads have no userspace memory and omit VmRSS.
        if let Some(value) = line.strip_prefix("VmRSS:") {
            let mut fields = value.split_ascii_whitespace();
            let kib = number(fields.next(), "resident memory")?;
            if fields.next() != Some("kB") || fields.next().is_some() {
                return Err(invalid("invalid resident memory unit"));
            }
            resident_memory_bytes = kib
                .checked_mul(1_024)
                .ok_or_else(|| invalid("resident memory is too large"))?;
        }
    }
    let uid = uid.ok_or_else(|| invalid("missing real UID"))?;
    Ok(Process {
        pid,
        name: name.into(),
        cpu_time_ms,
        resident_memory_bytes,
        start_time_ms,
        uid,
        owner: owners.get(&uid).cloned(),
    })
}

fn read(folder: &Path, name: &str) -> io::Result<String> {
    let bytes = fs::read(folder.join(name))
        .map_err(|error| io::Error::new(error.kind(), format!("{name}: {error}")))?;
    // Linux process names can contain bytes that are invalid in UTF-8.
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn to_ms(ticks: u128, rate: NonZeroU64) -> io::Result<u64> {
    u64::try_from(ticks * 1_000 / u128::from(rate.get()))
        .map_err(|_| invalid("clock tick count is too large"))
}

fn number(value: Option<&str>, field: &str) -> io::Result<u64> {
    value
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| invalid(&format!("invalid {field}")))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
