use super::*;
use au_core::TestCtx;
use std::fs::File;
use std::sync::atomic::{AtomicU64, Ordering};

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("au-system-sensor-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => {
                    fs::create_dir_all(path.join("sys/class/hwmon")).unwrap();
                    return Self(
                        TestCtx::new(path)
                            .with_setting("cpu_window_ms", "1")
                            .with_setting("proc_root", "proc")
                            .with_setting("sys_root", "sys"),
                    );
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.data_dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn seed(&self) {
        self.write("proc/stat", "cpu  20 5 15 50 10 0 0 0 12 2\ncpu0 0 0 0 0\n");
        self.write(
            "proc/meminfo",
            "MemTotal: 16777216 kB\nMemFree: 100 kB\nMemAvailable: 4194304 kB\n",
        );
    }

    fn read(&mut self) -> Response {
        run(Request::Read, &mut self.0).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
}

#[test]
fn reads_fresh_cpu_and_memory_with_the_same_job_id() {
    let mut scratch = Scratch::new();
    scratch.seed();
    let first = scratch.read();
    assert_eq!(first.cpu_use_percent, None);
    assert!(first.cpu_core_use_percent.is_empty());
    assert_eq!(
        first.memory,
        Some(Memory {
            total_bytes: 16 * 1024_u64.pow(3),
            used_bytes: 12 * 1024_u64.pow(3),
        })
    );
    assert!(first.unreadable.is_empty());
    assert!(first.temperatures.is_empty());
    assert!(first.fan_speeds.is_empty());
    scratch.write("proc/stat", "cpu 30 0 0 70\n");
    scratch.write("proc/meminfo", "MemTotal: 4 kB\nMemAvailable: 1 kB\n");
    let second = scratch.read();
    assert_eq!(second.cpu_use_percent, None);
    assert!(second.cpu_core_use_percent.is_empty());
    assert_eq!(second.memory.unwrap().used_bytes, 3072);
    assert!(!scratch.0.data_dir.join("jobs").exists());
    assert!(scratch.0.progress_calls >= 6);
}

#[test]
fn calculates_cpu_use_from_deltas_for_matching_cores() {
    let scratch = Scratch::new();
    let before = scratch.write(
        "proc/stat-before",
        "cpu 100 0 0 100 0 0 0 0 50 0\ncpu0 50 0 0 50\ncpu2 50 0 0 50\ncpu3 0 0 0 0\n",
    );
    let after = scratch.write(
        "proc/stat-after",
        "cpu 130 0 0 140 30 0 0 0 70 0\ncpu2 50 0 0 60\ncpu0 80 0 0 80\ncpu4 0 0 0 10\n",
    );
    let before = procfs::cpu(&fs::read_to_string(before).unwrap()).unwrap();
    let after = procfs::cpu(&fs::read_to_string(after).unwrap()).unwrap();
    let (aggregate, cores) = after.use_since(&before);
    assert_eq!(aggregate, Some(30.0));
    assert_eq!(cores, BTreeMap::from([(0, 50.0), (2, 0.0)]));
    assert_eq!(before.use_since(&after), (None, BTreeMap::new()));
}

#[test]
fn rejects_invalid_cpu_windows() {
    let mut scratch = Scratch::new();
    for value in ["bad", "0", "-1"] {
        scratch
            .0
            .settings
            .insert("cpu_window_ms".into(), value.into());
        let error = run(Request::Read, &mut scratch.0).unwrap_err();
        assert!(
            matches!(error, Error::InvalidSetting { name: "cpu_window_ms", value: actual } if actual == value)
        );
    }
}

#[test]
fn reads_hwmon_symlinks_with_optional_labels_and_absolute_root() {
    let mut scratch = Scratch::new();
    scratch.seed();
    let temp = scratch.write("sys/devices/gpu/temp1_input", "-3500\n");
    scratch.write("sys/devices/gpu/temp1_label", "edge\n");
    scratch.write("sys/devices/gpu/name", "amdgpu\n");
    scratch.write("sys/devices/gpu/fan2_input", "1700\n");
    scratch.write("sys/devices/gpu/temp1_max", "120000\n");
    scratch.write("sys/devices/gpu/power1_input", "25000\n");
    let sys = scratch.0.data_dir.join("sys");
    let chip = sys.join("class/hwmon/hwmon0");
    std::os::unix::fs::symlink(temp.parent().unwrap(), &chip).unwrap();
    scratch
        .0
        .settings
        .insert("sys_root".into(), sys.to_str().unwrap().into());
    let response = scratch.read();
    assert_eq!(
        response.temperatures,
        vec![Sensor {
            chip: "amdgpu".into(),
            path: chip.join("temp1_input"),
            label: Some("edge".into()),
            value: -3500,
        }]
    );
    assert_eq!(
        response.fan_speeds,
        vec![Sensor {
            chip: "amdgpu".into(),
            path: chip.join("fan2_input"),
            label: None,
            value: 1700,
        }]
    );
    assert!(response.unreadable.is_empty());
}

#[test]
fn reports_missing_sources() {
    let mut scratch = Scratch::new();
    scratch
        .0
        .settings
        .insert("sys_root".into(), "missing".into());
    let response = scratch.read();
    assert_eq!(response.cpu_use_percent, None);
    assert_eq!(response.memory, None);
    assert_eq!(response.unreadable.len(), 3);
    assert_eq!(scratch.0.logs.len(), 3);
    assert!(
        scratch
            .0
            .logs
            .iter()
            .all(|line| line.level == Level::Yellow)
    );
}

#[test]
fn rejects_malformed_proc_counters() {
    let mut scratch = Scratch::new();
    for (cpu, memory) in [
        ("cpu0 1 2 3 4", "MemTotal: 1 kB"),
        ("cpu 1 2 3", "MemTotal: 1 kB\nMemAvailable: 2 kB"),
        ("cpu x 2 3 4", "MemTotal: x kB\nMemAvailable: 0 kB"),
        (
            "cpu 18446744073709551615 1 0 0",
            "MemTotal: 18446744073709551615 kB\nMemAvailable: 0 kB",
        ),
    ] {
        scratch.write("proc/stat", cpu);
        scratch.write("proc/meminfo", memory);
        let response = scratch.read();
        assert!(response.cpu_use_percent.is_none());
        assert!(response.memory.is_none());
        assert_eq!(response.unreadable.len(), 2);
    }
}

#[test]
fn rejects_invalid_memory_units() {
    let mut scratch = Scratch::new();
    scratch.seed();
    let path = scratch.write("proc/meminfo", "MemTotal: 1 B\nMemAvailable: 0 kB");
    let response = scratch.read();
    assert_eq!(response.memory, None);
    assert_eq!(response.unreadable.len(), 1);
    assert_eq!(response.unreadable[0].path, path);
}

#[test]
fn keeps_readable_channels_when_hwmon_files_fail() {
    let mut scratch = Scratch::new();
    scratch.seed();
    scratch.write("sys/class/hwmon/hwmon0/temp1_input", "bad");
    scratch.write("sys/class/hwmon/hwmon0/temp2_input", "21000");
    scratch.write("sys/class/hwmon/hwmon0/temp2_label", " ");
    scratch.write("sys/class/hwmon/hwmon0/fan1_input", "-1");
    let response = scratch.read();
    assert_eq!(response.temperatures.len(), 1);
    assert_eq!(response.temperatures[0].chip, "hwmon0");
    assert_eq!(response.temperatures[0].label, None);
    assert_eq!(response.temperatures[0].value, 21000);
    assert!(response.fan_speeds.is_empty());
    assert_eq!(response.unreadable.len(), 4);
    assert!(
        scratch
            .0
            .logs
            .iter()
            .all(|line| line.level == Level::Yellow)
    );
}

#[test]
fn rejects_invalid_roots() {
    let mut scratch = Scratch::new();
    for name in ["proc_root", "sys_root"] {
        let value = if name == "proc_root" { "" } else { "bad\0path" };
        let old_value = scratch
            .0
            .settings
            .insert(name.into(), value.into())
            .unwrap();
        let error = run(Request::Read, &mut scratch.0).unwrap_err();
        assert!(matches!(error, Error::InvalidSetting { name: actual, .. } if name == actual));
        assert!(error.to_string().contains(name));
        scratch.0.settings.insert(name.into(), old_value);
    }
}

#[test]
fn deletes_only_stale_temp_files_in_the_data_folder() {
    let mut scratch = Scratch::new();
    scratch.seed();
    let old = scratch.write(".sensor.tmp-old", "");
    let young = scratch.write(".sensor.tmp-young", "");
    let other = scratch.write("sensor.tmp-other", "");
    let external = scratch.write("proc/.sensor.tmp-old", "");
    for path in [&old, &other, &external] {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3601))
            .unwrap();
    }
    scratch.read();
    assert!(!old.exists());
    assert!(young.exists());
    assert!(other.exists());
    assert!(external.exists());
    assert_eq!(scratch.0.logs.len(), 1);
    assert_eq!(scratch.0.logs[0].level, Level::Info);
    assert!(scratch.0.logs[0].message.contains(".sensor.tmp-old"));
}

#[test]
fn stops_before_reading_sources() {
    let mut scratch = Scratch::new();
    scratch.seed();
    scratch.0.stop_after_emits = Some(0);
    assert_eq!(scratch.read(), Response::default());
    assert_eq!(scratch.0.progress_calls, 0);
    assert!(scratch.0.emitted.is_empty());
}
