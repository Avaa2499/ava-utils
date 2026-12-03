//! Reads how hard the machine is working. See README.md for the rules.
//!
//! One door: [`run`]. One command: [`Request::Read`] ("read now").
//!
//! CPU use is a rate, so the crate keeps the kernel's CPU counters from its last
//! reading in its own data folder and gives the use since then. Readings are
//! only made when asked; repeated readings come from the wiring (clock → system-sensor).
//! The first reading (or the first after a reboot) gives the use since boot.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use au_core::{Ctx, Level};

/// Default for the `proc_root` setting.
pub const DEFAULT_PROC_ROOT: &str = "/proc";
/// Default for the `sys_root` setting.
pub const DEFAULT_SYS_ROOT: &str = "/sys";

/// The file in the data folder that holds the last CPU counters.
const LAST_CPU_FILE: &str = "last-cpu";

/// One variant per command in `manifest.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// "read now": one reading of the machine.
    Read,
}

/// One reading of the machine.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub cpu: CpuUse,
    pub memory: Memory,
    /// Every temperature sensor found. Empty if the machine exposes none.
    pub temperatures: Vec<Temperature>,
    /// Every fan that reports its speed. Empty if none do.
    pub fans: Vec<Fan>,
}

/// CPU use in percent (0 to 100) since the last reading.
#[derive(Debug, Clone, PartialEq)]
pub struct CpuUse {
    /// All cores together.
    pub total_percent: f64,
    /// One entry per core, in the kernel's order (`cpu0`, `cpu1`, ...).
    pub cores_percent: Vec<f64>,
    /// True if there was no earlier reading to compare with (first reading,
    /// or the machine rebooted), so the figures are the average since boot.
    pub since_boot: bool,
}

/// Memory, in bytes, from `/proc/meminfo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    pub total_bytes: u64,
    /// What programs could still get without swapping (`MemAvailable`).
    pub available_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_free_bytes: u64,
}

impl Memory {
    /// Bytes in use: total minus available.
    pub fn used_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.available_bytes)
    }

    /// Percent of memory in use (0 if the total is unknown).
    pub fn used_percent(&self) -> f64 {
        if self.total_bytes == 0 {
            0.0
        } else {
            self.used_bytes() as f64 / self.total_bytes as f64 * 100.0
        }
    }
}

/// What a sensor measures, guessed from its hwmon driver name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Component {
    Cpu,
    Gpu,
    Drive,
    Other,
}

/// One temperature sensor.
#[derive(Debug, Clone, PartialEq)]
pub struct Temperature {
    pub component: Component,
    /// The hwmon driver name, e.g. `coretemp`, `amdgpu`, `nvme`.
    pub chip: String,
    /// The sensor's own label if it has one (e.g. `Package id 0`), else `temp1`.
    pub label: String,
    pub celsius: f64,
}

/// One fan.
#[derive(Debug, Clone, PartialEq)]
pub struct Fan {
    pub component: Component,
    /// The hwmon driver name.
    pub chip: String,
    /// The fan's own label if it has one, else `fan1`.
    pub label: String,
    pub rpm: u64,
}

/// Why a reading could not be made. A missing temperature or fan sensor is
/// not an error; it is simply left out.
#[derive(Debug)]
pub enum Error {
    /// `/proc/stat` or `/proc/meminfo` could not be read.
    Unreadable { path: PathBuf, source: io::Error },
    /// `/proc/stat` or `/proc/meminfo` did not have the expected shape.
    Malformed { path: PathBuf, what: &'static str },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unreadable { path, source } => {
                write!(f, "cannot read {}: {source}", path.display())
            }
            Error::Malformed { path, what } => {
                write!(f, "unexpected content in {}: {what}", path.display())
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Unreadable { source, .. } => Some(source),
            Error::Malformed { .. } => None,
        }
    }
}

/// The crate's one door.
pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    match request {
        Request::Read => {
            let proc_root = PathBuf::from(
                ctx.setting("proc_root")
                    .unwrap_or_else(|| DEFAULT_PROC_ROOT.to_string()),
            );
            let sys_root = PathBuf::from(
                ctx.setting("sys_root")
                    .unwrap_or_else(|| DEFAULT_SYS_ROOT.to_string()),
            );
            read(&proc_root, &sys_root, ctx)
        }
    }
}

/// The kernel's running CPU time counters, in clock ticks since boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct CpuTimes {
    user: u64,
    nice: u64,
    system: u64,
    idle: u64,
    iowait: u64,
    irq: u64,
    softirq: u64,
    steal: u64,
}

impl CpuTimes {
    fn fields(&self) -> [u64; 8] {
        [
            self.user,
            self.nice,
            self.system,
            self.idle,
            self.iowait,
            self.irq,
            self.softirq,
            self.steal,
        ]
    }

    fn from_fields(rest: &str) -> CpuTimes {
        let mut v = rest
            .split_whitespace()
            .map(|s| s.parse::<u64>().unwrap_or(0));
        let mut next = || v.next().unwrap_or(0);
        CpuTimes {
            user: next(),
            nice: next(),
            system: next(),
            idle: next(),
            iowait: next(),
            irq: next(),
            softirq: next(),
            steal: next(),
            // guest and guest_nice are already counted in user and nice.
        }
    }

    /// Ticks spent doing nothing (idle and waiting for drives).
    fn idle_ticks(&self) -> u64 {
        self.idle.saturating_add(self.iowait)
    }

    /// All ticks counted.
    fn total_ticks(&self) -> u64 {
        self.fields().iter().fold(0u64, |a, b| a.saturating_add(*b))
    }
}

/// All cores together, then one entry per core.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CpuCounters {
    total: CpuTimes,
    cores: Vec<CpuTimes>,
}

fn read(proc_root: &Path, sys_root: &Path, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let stat_path = proc_root.join("stat");
    let now = parse_stat(&read_file(&stat_path)?).ok_or(Error::Malformed {
        path: stat_path,
        what: "no cpu line",
    })?;
    ctx.progress();

    let meminfo_path = proc_root.join("meminfo");
    let memory = parse_meminfo(&read_file(&meminfo_path)?).ok_or(Error::Malformed {
        path: meminfo_path,
        what: "no MemTotal line",
    })?;
    ctx.progress();

    let (temperatures, fans) = read_hwmon(&sys_root.join("class/hwmon"), ctx);

    let last_path = ctx.data_dir().join(LAST_CPU_FILE);
    let last = fs::read_to_string(&last_path)
        .ok()
        .and_then(|s| parse_last(&s));
    let cpu = cpu_use(last.as_ref(), &now);
    if cpu.since_boot {
        ctx.log(
            Level::Info,
            "no earlier CPU reading to compare with: CPU use is since boot",
        );
    }
    if let Err(e) = fs::write(&last_path, format_last(&now)) {
        ctx.log(
            Level::Yellow,
            &format!(
                "cannot save CPU counters to {}: {e}; next CPU use will be since boot",
                last_path.display()
            ),
        );
    }

    Ok(Response {
        cpu,
        memory,
        temperatures,
        fans,
    })
}

/// CPU use between `last` and `now`. Without a usable `last` (none, or the
/// counters went backwards after a reboot), compares with zero: use since boot.
fn cpu_use(last: Option<&CpuCounters>, now: &CpuCounters) -> CpuUse {
    let zero = CpuTimes::default();
    let last = last.filter(|l| l.total.total_ticks() <= now.total.total_ticks());
    let since_boot = last.is_none();
    let before_total = last.map_or(zero, |l| l.total);
    CpuUse {
        total_percent: busy_percent(&before_total, &now.total),
        cores_percent: now
            .cores
            .iter()
            .enumerate()
            .map(|(i, core)| {
                let before = last.and_then(|l| l.cores.get(i)).copied();
                let before = before
                    .filter(|b| b.total_ticks() <= core.total_ticks())
                    .unwrap_or(zero);
                busy_percent(&before, core)
            })
            .collect(),
        since_boot,
    }
}

fn busy_percent(before: &CpuTimes, after: &CpuTimes) -> f64 {
    let total = after.total_ticks().saturating_sub(before.total_ticks());
    if total == 0 {
        return 0.0;
    }
    let idle = after.idle_ticks().saturating_sub(before.idle_ticks());
    let busy = total.saturating_sub(idle);
    busy as f64 * 100.0 / total as f64
}

/// The saved counters: one line per `cpu` line, eight numbers each, total first.
fn format_last(c: &CpuCounters) -> String {
    std::iter::once(&c.total)
        .chain(&c.cores)
        .map(|t| {
            let f = t.fields().map(|n| n.to_string());
            f.join(" ") + "\n"
        })
        .collect()
}

fn parse_last(text: &str) -> Option<CpuCounters> {
    let mut lines = text.lines().map(|l| {
        let n = l.split_whitespace().count();
        let ok = n == 8 && l.split_whitespace().all(|s| s.parse::<u64>().is_ok());
        ok.then(|| CpuTimes::from_fields(l))
    });
    let total = lines.next()??;
    let cores = lines.collect::<Option<Vec<_>>>()?;
    Some(CpuCounters { total, cores })
}

fn read_file(path: &Path) -> Result<String, Error> {
    fs::read_to_string(path).map_err(|source| Error::Unreadable {
        path: path.to_path_buf(),
        source,
    })
}

fn parse_stat(text: &str) -> Option<CpuCounters> {
    let mut total = None;
    let mut cores = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("cpu ") {
            total = Some(CpuTimes::from_fields(rest));
        } else if let Some(rest) = line.strip_prefix("cpu") {
            let mut parts = rest.splitn(2, char::is_whitespace);
            let idx = parts.next().unwrap_or("");
            if !idx.is_empty() && idx.bytes().all(|b| b.is_ascii_digit()) {
                cores.push(CpuTimes::from_fields(parts.next().unwrap_or("")));
            }
        }
    }
    total.map(|total| CpuCounters { total, cores })
}

fn parse_meminfo(text: &str) -> Option<Memory> {
    let kb = |key: &str| -> Option<u64> {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
            .map(|v| v.saturating_mul(1024))
    };
    let total_bytes = kb("MemTotal")?;
    // Kernels before 3.14 have no MemAvailable; fall back to free + cache.
    let available_bytes = kb("MemAvailable").unwrap_or_else(|| {
        [kb("MemFree"), kb("Buffers"), kb("Cached")]
            .iter()
            .fold(0u64, |a, b| a.saturating_add(b.unwrap_or(0)))
    });
    Some(Memory {
        total_bytes,
        available_bytes: available_bytes.min(total_bytes),
        swap_total_bytes: kb("SwapTotal").unwrap_or(0),
        swap_free_bytes: kb("SwapFree").unwrap_or(0),
    })
}

/// Guesses what a hwmon chip measures from its driver name.
fn component_of_chip(chip: &str) -> Component {
    const CPU: &[&str] = &[
        "coretemp",
        "k10temp",
        "k8temp",
        "zenpower",
        "fam15h_power",
        "cpu_thermal",
        "cpu-thermal",
        "soc_thermal",
        "x86_pkg_temp",
        "via_cputemp",
    ];
    const GPU: &[&str] = &[
        "amdgpu",
        "radeon",
        "nouveau",
        "i915",
        "xe",
        "gpu_thermal",
        "gpu-thermal",
    ];
    const DRIVE: &[&str] = &["nvme", "drivetemp"];
    if CPU.contains(&chip) {
        Component::Cpu
    } else if GPU.contains(&chip) {
        Component::Gpu
    } else if DRIVE.contains(&chip) {
        Component::Drive
    } else {
        Component::Other
    }
}

fn read_trimmed(path: &Path) -> Option<String> {
    let s = fs::read_to_string(path).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// Reads every `hwmonN` folder. Anything missing or odd is skipped.
fn read_hwmon(class_dir: &Path, ctx: &mut dyn Ctx<Response>) -> (Vec<Temperature>, Vec<Fan>) {
    let mut temps = Vec::new();
    let mut fans = Vec::new();
    let Ok(entries) = fs::read_dir(class_dir) else {
        return (temps, fans);
    };
    let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    dirs.sort_by_key(|p| natural_key(p.file_name().and_then(|n| n.to_str()).unwrap_or("")));

    for dir in dirs {
        ctx.progress();
        let chip = read_trimmed(&dir.join("name")).unwrap_or_default();
        let component = component_of_chip(&chip);
        let Ok(files) = fs::read_dir(&dir) else {
            continue;
        };
        let mut names: Vec<String> = files
            .flatten()
            .filter_map(|f| f.file_name().into_string().ok())
            .collect();
        names.sort_by_key(|n| natural_key(n));

        for name in names {
            if let Some(base) = sensor_base(&name, "temp") {
                let Some(milli) =
                    read_trimmed(&dir.join(&name)).and_then(|s| s.parse::<i64>().ok())
                else {
                    continue;
                };
                temps.push(Temperature {
                    component,
                    chip: chip.clone(),
                    label: read_trimmed(&dir.join(format!("{base}_label"))).unwrap_or(base),
                    celsius: milli as f64 / 1000.0,
                });
            } else if let Some(base) = sensor_base(&name, "fan") {
                let Some(rpm) = read_trimmed(&dir.join(&name)).and_then(|s| s.parse::<u64>().ok())
                else {
                    continue;
                };
                fans.push(Fan {
                    component,
                    chip: chip.clone(),
                    label: read_trimmed(&dir.join(format!("{base}_label"))).unwrap_or(base),
                    rpm,
                });
            }
        }
    }
    (temps, fans)
}

/// For `temp3_input` and kind `temp`, gives `temp3`.
fn sensor_base(file: &str, kind: &str) -> Option<String> {
    let base = file.strip_suffix("_input")?;
    let n = base.strip_prefix(kind)?;
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then(|| base.to_string())
}

/// Sort key so `hwmon10` comes after `hwmon2`.
fn natural_key(s: &str) -> (String, u64, String) {
    let start = s.find(|c: char| c.is_ascii_digit()).unwrap_or(s.len());
    let end = s[start..]
        .find(|c: char| !c.is_ascii_digit())
        .map_or(s.len(), |i| start + i);
    (
        s[..start].to_string(),
        s[start..end].parse().unwrap_or(0),
        s[end..].to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use au_core::TestCtx;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A temp directory removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "system-sensor-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }
        fn write(&self, rel: &str, contents: &str) {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            fs::write(p, contents).expect("write");
        }
        fn ctx(&self) -> TestCtx<Response> {
            let proc_root = self.0.join("proc");
            let sys_root = self.0.join("sys");
            TestCtx::new(self.0.join("data"))
                .with_setting("proc_root", proc_root.to_str().expect("utf-8"))
                .with_setting("sys_root", sys_root.to_str().expect("utf-8"))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const STAT: &str = "cpu  100 0 50 800 50 0 0 0 0 0\n\
                        cpu0 60 0 20 400 20 0 0 0 0 0\n\
                        cpu1 40 0 30 400 30 0 0 0 0 0\n\
                        intr 1 2 3\n\
                        btime 1700000000\n";

    const MEMINFO: &str = "MemTotal:       16000000 kB\n\
                           MemFree:         2000000 kB\n\
                           MemAvailable:    8000000 kB\n\
                           Buffers:          100000 kB\n\
                           Cached:          3000000 kB\n\
                           SwapTotal:       4000000 kB\n\
                           SwapFree:        3000000 kB\n";

    fn fake_machine() -> TempDir {
        let t = TempDir::new();
        t.write("proc/stat", STAT);
        t.write("proc/meminfo", MEMINFO);
        t.write("sys/class/hwmon/hwmon0/name", "coretemp\n");
        t.write("sys/class/hwmon/hwmon0/temp1_input", "45000\n");
        t.write("sys/class/hwmon/hwmon0/temp1_label", "Package id 0\n");
        t.write("sys/class/hwmon/hwmon0/temp2_input", "41500\n");
        t.write("sys/class/hwmon/hwmon0/temp1_max", "100000\n");
        t.write("sys/class/hwmon/hwmon2/name", "amdgpu\n");
        t.write("sys/class/hwmon/hwmon2/temp1_input", "52000\n");
        t.write("sys/class/hwmon/hwmon2/fan1_input", "1200\n");
        t.write("sys/class/hwmon/hwmon10/name", "nvme\n");
        t.write("sys/class/hwmon/hwmon10/temp1_input", "38850\n");
        t.write("sys/class/hwmon/hwmon10/temp1_label", "Composite\n");
        t.write("sys/class/hwmon/hwmon3/name", "nct6775\n");
        t.write("sys/class/hwmon/hwmon3/fan2_input", "900\n");
        t.write("sys/class/hwmon/hwmon3/fan2_label", "CPU fan\n");
        // A sensor that fails to read (the kernel returns an error): skipped.
        t.write("sys/class/hwmon/hwmon3/temp1_input", "");
        t
    }

    #[test]
    fn reads_fake_machine() {
        let t = fake_machine();
        let mut ctx = t.ctx();
        let r = run(Request::Read, &mut ctx).expect("read");

        // First reading: since boot. 150 busy of 1000 ticks overall.
        assert!(r.cpu.since_boot);
        assert_eq!(r.cpu.total_percent, 15.0);
        assert_eq!(r.cpu.cores_percent, vec![16.0, 14.0]);

        assert_eq!(r.memory.total_bytes, 16_000_000 * 1024);
        assert_eq!(r.memory.available_bytes, 8_000_000 * 1024);
        assert_eq!(r.memory.swap_free_bytes, 3_000_000 * 1024);
        assert_eq!(r.memory.used_percent(), 50.0);

        let temps: Vec<(Component, &str, &str, f64)> = r
            .temperatures
            .iter()
            .map(|t| (t.component, t.chip.as_str(), t.label.as_str(), t.celsius))
            .collect();
        assert_eq!(
            temps,
            vec![
                (Component::Cpu, "coretemp", "Package id 0", 45.0),
                (Component::Cpu, "coretemp", "temp2", 41.5),
                (Component::Gpu, "amdgpu", "temp1", 52.0),
                (Component::Drive, "nvme", "Composite", 38.85),
            ]
        );
        let fans: Vec<(Component, &str, &str, u64)> = r
            .fans
            .iter()
            .map(|f| (f.component, f.chip.as_str(), f.label.as_str(), f.rpm))
            .collect();
        assert_eq!(
            fans,
            vec![
                (Component::Gpu, "amdgpu", "fan1", 1200),
                (Component::Other, "nct6775", "CPU fan", 900),
            ]
        );

        // stat, meminfo, and one per hwmon folder.
        assert_eq!(ctx.progress_calls, 6);
        assert!(ctx.logs.iter().any(|l| l.message.contains("since boot")));
        assert!(ctx.emitted.is_empty());
    }

    #[test]
    fn cpu_use_since_last_reading() {
        let t = fake_machine();
        let mut ctx = t.ctx();
        run(Request::Read, &mut ctx).expect("first");
        // 100 more ticks: 30 busy + 70 idle overall; cpu0 all busy, cpu1 all idle.
        t.write(
            "proc/stat",
            "cpu  120 0 60 860 60 0 0 0 0 0\n\
             cpu0 80 0 30 400 20 0 0 0 0 0\n\
             cpu1 40 0 30 460 40 0 0 0 0 0\n",
        );
        let mut ctx = t.ctx();
        let r = run(Request::Read, &mut ctx).expect("second");
        assert!(!r.cpu.since_boot);
        assert_eq!(r.cpu.total_percent, 30.0);
        assert_eq!(r.cpu.cores_percent, vec![100.0, 0.0]);
        assert!(ctx.logs.is_empty());

        // Nothing moved since: 0.
        let r = run(Request::Read, &mut t.ctx()).expect("third");
        assert!(!r.cpu.since_boot);
        assert_eq!(r.cpu.total_percent, 0.0);
    }

    #[test]
    fn reboot_counts_since_boot() {
        let t = fake_machine();
        t.write(
            "data/last-cpu",
            "9000 0 0 9000 0 0 0 0\n9000 0 0 9000 0 0 0 0\n",
        );
        let r = run(Request::Read, &mut t.ctx()).expect("read");
        assert!(r.cpu.since_boot);
        assert_eq!(r.cpu.total_percent, 15.0);
    }

    #[test]
    fn new_core_compared_with_zero() {
        let t = fake_machine();
        // Last reading knew only cpu0.
        t.write(
            "data/last-cpu",
            "50 0 50 800 50 0 0 0\n60 0 20 300 20 0 0 0\n",
        );
        let r = run(Request::Read, &mut t.ctx()).expect("read");
        assert!(!r.cpu.since_boot);
        // total: 50 more ticks, 50 busy. cpu0: 100 idle ticks. cpu1: since boot.
        assert_eq!(r.cpu.total_percent, 100.0);
        assert_eq!(r.cpu.cores_percent, vec![0.0, 14.0]);
    }

    #[test]
    fn corrupt_saved_counters_are_ignored() {
        let t = fake_machine();
        t.write("data/last-cpu", "garbage\n");
        let r = run(Request::Read, &mut t.ctx()).expect("read");
        assert!(r.cpu.since_boot);
        let saved = fs::read_to_string(t.0.join("data/last-cpu")).expect("saved");
        assert_eq!(
            parse_last(&saved),
            parse_stat(STAT),
            "counters saved for next time"
        );
    }

    #[test]
    fn unsaveable_counters_are_a_warning_not_an_error() {
        let t = fake_machine();
        // A folder where the file should go: writing fails.
        fs::create_dir_all(t.0.join("data/last-cpu")).expect("mkdir");
        let mut ctx = t.ctx();
        run(Request::Read, &mut ctx).expect("read");
        assert!(ctx.logs.iter().any(|l| l.level == Level::Yellow));
    }

    #[test]
    fn no_sensors_is_not_an_error() {
        let t = TempDir::new();
        t.write("proc/stat", STAT);
        t.write("proc/meminfo", MEMINFO);
        let r = run(Request::Read, &mut t.ctx()).expect("read");
        assert!(r.temperatures.is_empty());
        assert!(r.fans.is_empty());
    }

    #[test]
    fn old_kernel_without_memavailable() {
        let t = TempDir::new();
        t.write("proc/stat", STAT);
        t.write(
            "proc/meminfo",
            "MemTotal: 1000 kB\nMemFree: 200 kB\nBuffers: 50 kB\nCached: 250 kB\n",
        );
        let r = run(Request::Read, &mut t.ctx()).expect("read");
        assert_eq!(r.memory.available_bytes, 500 * 1024);
        assert_eq!(r.memory.swap_total_bytes, 0);
    }

    #[test]
    fn missing_proc_files_are_errors() {
        let t = TempDir::new();
        let e = run(Request::Read, &mut t.ctx()).expect_err("no files");
        assert!(matches!(e, Error::Unreadable { .. }));
        assert!(e.to_string().starts_with("cannot read "));
        assert!(std::error::Error::source(&e).is_some());

        t.write("proc/stat", "intr 1\n");
        t.write("proc/meminfo", MEMINFO);
        assert!(matches!(
            run(Request::Read, &mut t.ctx()),
            Err(Error::Malformed {
                what: "no cpu line",
                ..
            })
        ));
        t.write("proc/stat", STAT);
        t.write("proc/meminfo", "Garbage\n");
        assert!(matches!(
            run(Request::Read, &mut t.ctx()),
            Err(Error::Malformed {
                what: "no MemTotal line",
                ..
            })
        ));
    }

    #[test]
    fn helpers() {
        assert_eq!(
            sensor_base("temp12_input", "temp").as_deref(),
            Some("temp12")
        );
        assert_eq!(sensor_base("temp_input", "temp"), None);
        assert_eq!(sensor_base("temp1_max", "temp"), None);
        assert_eq!(sensor_base("fan1_input", "temp"), None);
        assert_eq!(component_of_chip("k10temp"), Component::Cpu);
        assert_eq!(component_of_chip("acpitz"), Component::Other);
        let mut v = vec!["hwmon10", "hwmon2", "hwmon1"];
        v.sort_by_key(|s| natural_key(s));
        assert_eq!(v, vec!["hwmon1", "hwmon2", "hwmon10"]);
        let c = parse_stat(STAT).expect("stat");
        assert_eq!(parse_last(&format_last(&c)), Some(c));
    }

    #[test]
    fn smoke_real_machine() {
        if !Path::new("/proc/stat").exists() {
            return;
        }
        // Real /proc and /sys (the defaults), read-only; only the data folder is written.
        let t = TempDir::new();
        let mut ctx: TestCtx<Response> = TestCtx::new(t.0.join("data"));
        let r = run(Request::Read, &mut ctx).expect("real /proc");
        assert!(r.memory.total_bytes > 0);
        assert!((0.0..=100.0).contains(&r.cpu.total_percent));
        assert!(!r.cpu.cores_percent.is_empty());
    }
}
