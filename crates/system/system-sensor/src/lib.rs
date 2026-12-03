//! Reads how hard the machine is working.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! Input: a [`Request`] ("read now", plus where /proc and /sys live).
//! Output: a [`Reading`] with CPU counters, memory, temperatures and fan speeds.
//!
//! CPU use is a rate, so one reading holds the kernel's running CPU counters
//! and [`cpu_usage_between`] turns two readings (taken by whoever asks, e.g. on
//! clock ticks) into percentages. This crate never samples in the background.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// "Read now": where the kernel's files live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The root of the proc filesystem, normally `/proc`.
    pub proc_root: PathBuf,
    /// The root of the sys filesystem, normally `/sys`.
    pub sys_root: PathBuf,
}

impl Request {
    /// A request for the real machine: `/proc` and `/sys`.
    pub fn system() -> Self {
        Self {
            proc_root: PathBuf::from("/proc"),
            sys_root: PathBuf::from("/sys"),
        }
    }
}

/// One reading of the machine.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    /// All cores together.
    pub cpu_total: CpuTimes,
    /// One entry per core, in the kernel's order (`cpu0`, `cpu1`, ...).
    pub cpu_cores: Vec<CpuTimes>,
    pub memory: Memory,
    /// Every temperature sensor found. Empty if the machine exposes none.
    pub temperatures: Vec<Temperature>,
    /// Every fan that reports its speed. Empty if none do.
    pub fans: Vec<Fan>,
}

/// The kernel's running CPU time counters, in clock ticks since boot.
///
/// On their own they only say how the time has been spent since boot; compare
/// two readings with [`cpu_usage_between`] for current use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CpuTimes {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuTimes {
    /// Ticks spent doing nothing (idle and waiting for drives).
    pub fn idle_ticks(&self) -> u64 {
        self.idle.saturating_add(self.iowait)
    }

    /// All ticks counted.
    pub fn total_ticks(&self) -> u64 {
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
        .iter()
        .fold(0u64, |a, b| a.saturating_add(*b))
    }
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

/// Reads this machine now (`/proc`, `/sys`).
pub fn read_system() -> Result<Reading, Error> {
    read(&Request::system())
}

/// Reads the machine under the request's roots, once.
pub fn read(request: &Request) -> Result<Reading, Error> {
    let stat_path = request.proc_root.join("stat");
    let (cpu_total, cpu_cores) = parse_stat(&read_file(&stat_path)?).ok_or(Error::Malformed {
        path: stat_path,
        what: "no cpu line",
    })?;

    let meminfo_path = request.proc_root.join("meminfo");
    let memory = parse_meminfo(&read_file(&meminfo_path)?).ok_or(Error::Malformed {
        path: meminfo_path,
        what: "no MemTotal line",
    })?;

    let (temperatures, fans) = read_hwmon(&request.sys_root.join("class/hwmon"));

    Ok(Reading {
        cpu_total,
        cpu_cores,
        memory,
        temperatures,
        fans,
    })
}

/// CPU use between two readings, in percent (0 to 100).
#[derive(Debug, Clone, PartialEq)]
pub struct CpuUsage {
    /// All cores together.
    pub total_percent: f64,
    /// One entry per core present in both readings.
    pub cores_percent: Vec<f64>,
}

/// CPU use over the time between `before` and `after`.
///
/// Counters that did not move (no time passed, or readings swapped) give 0.
pub fn cpu_usage_between(before: &Reading, after: &Reading) -> CpuUsage {
    CpuUsage {
        total_percent: busy_percent(&before.cpu_total, &after.cpu_total),
        cores_percent: before
            .cpu_cores
            .iter()
            .zip(&after.cpu_cores)
            .map(|(b, a)| busy_percent(b, a))
            .collect(),
    }
}

fn busy_percent(before: &CpuTimes, after: &CpuTimes) -> f64 {
    let total = after.total_ticks().saturating_sub(before.total_ticks());
    if total == 0 {
        return 0.0;
    }
    let idle = after.idle_ticks().saturating_sub(before.idle_ticks());
    let busy = total.saturating_sub(idle);
    busy as f64 / total as f64 * 100.0
}

fn read_file(path: &Path) -> Result<String, Error> {
    fs::read_to_string(path).map_err(|source| Error::Unreadable {
        path: path.to_path_buf(),
        source,
    })
}

fn parse_cpu_line(rest: &str) -> CpuTimes {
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

fn parse_stat(text: &str) -> Option<(CpuTimes, Vec<CpuTimes>)> {
    let mut total = None;
    let mut cores = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("cpu ") {
            total = Some(parse_cpu_line(rest));
        } else if let Some(rest) = line.strip_prefix("cpu") {
            let mut parts = rest.splitn(2, char::is_whitespace);
            let idx = parts.next().unwrap_or("");
            if !idx.is_empty() && idx.bytes().all(|b| b.is_ascii_digit()) {
                cores.push(parse_cpu_line(parts.next().unwrap_or("")));
            }
        }
    }
    total.map(|t| (t, cores))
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
pub fn component_of_chip(chip: &str) -> Component {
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
fn read_hwmon(class_dir: &Path) -> (Vec<Temperature>, Vec<Fan>) {
    let mut temps = Vec::new();
    let mut fans = Vec::new();
    let Ok(entries) = fs::read_dir(class_dir) else {
        return (temps, fans);
    };
    let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    dirs.sort_by_key(|p| natural_key(p.file_name().and_then(|n| n.to_str()).unwrap_or("")));

    for dir in dirs {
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
        fn request(&self) -> Request {
            Request {
                proc_root: self.0.join("proc"),
                sys_root: self.0.join("sys"),
            }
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
        let r = read(&t.request()).expect("read");

        assert_eq!(r.cpu_total.user, 100);
        assert_eq!(r.cpu_total.idle, 800);
        assert_eq!(r.cpu_total.total_ticks(), 1000);
        assert_eq!(r.cpu_cores.len(), 2);
        assert_eq!(r.cpu_cores[1].system, 30);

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
    }

    #[test]
    fn no_sensors_is_not_an_error() {
        let t = TempDir::new();
        t.write("proc/stat", STAT);
        t.write("proc/meminfo", MEMINFO);
        let r = read(&t.request()).expect("read");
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
        let r = read(&t.request()).expect("read");
        assert_eq!(r.memory.available_bytes, 500 * 1024);
        assert_eq!(r.memory.swap_total_bytes, 0);
    }

    #[test]
    fn missing_proc_files_are_errors() {
        let t = TempDir::new();
        assert!(matches!(read(&t.request()), Err(Error::Unreadable { .. })));
        t.write("proc/stat", "intr 1\n");
        t.write("proc/meminfo", MEMINFO);
        assert!(matches!(
            read(&t.request()),
            Err(Error::Malformed {
                what: "no cpu line",
                ..
            })
        ));
        t.write("proc/stat", STAT);
        t.write("proc/meminfo", "Garbage\n");
        assert!(matches!(
            read(&t.request()),
            Err(Error::Malformed {
                what: "no MemTotal line",
                ..
            })
        ));
    }

    #[test]
    fn cpu_usage_from_two_readings() {
        let t = fake_machine();
        let before = read(&t.request()).expect("before");
        // 100 more ticks: 30 busy + 70 idle overall; cpu0 all busy, cpu1 all idle.
        t.write(
            "proc/stat",
            "cpu  120 0 60 860 60 0 0 0 0 0\n\
             cpu0 80 0 30 400 20 0 0 0 0 0\n\
             cpu1 40 0 30 460 40 0 0 0 0 0\n",
        );
        let after = read(&t.request()).expect("after");
        let u = cpu_usage_between(&before, &after);
        assert_eq!(u.total_percent, 30.0);
        assert_eq!(u.cores_percent, vec![100.0, 0.0]);
        // Same reading twice: nothing moved.
        assert_eq!(cpu_usage_between(&after, &after).total_percent, 0.0);
        // Swapped readings do not underflow.
        assert_eq!(cpu_usage_between(&after, &before).total_percent, 0.0);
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
    }

    #[test]
    fn smoke_real_machine() {
        if !Path::new("/proc/stat").exists() {
            return;
        }
        let r = read_system().expect("real /proc");
        assert!(r.memory.total_bytes > 0);
        assert!(r.cpu_total.total_ticks() > 0);
    }
}
