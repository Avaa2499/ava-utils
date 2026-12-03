use super::*;
use au_core::TestCtx;
use std::fs::File;
use std::sync::atomic::{AtomicU64, Ordering};

struct Scratch {
    root: PathBuf,
    ctx: TestCtx<Response>,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("au-process-lister-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => break path,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        };
        let proc = root.join("proc");
        let passwd = root.join("passwd");
        fs::create_dir(&proc).unwrap();
        fs::write(proc.join("stat"), "cpu 1 2 3\nbtime 1700000000\n").unwrap();
        fs::write(&passwd, "ava:x:1000:1000::/home/ava:/bin/sh\n").unwrap();
        let ctx = TestCtx::new(root.join("data"))
            .with_setting("proc_root", proc.to_str().unwrap())
            .with_setting("passwd", passwd.to_str().unwrap());
        Self { root, ctx }
    }

    fn process(&self, pid: u64, name: &str, status: &str) -> PathBuf {
        let folder = self.root.join("proc").join(pid.to_string());
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("stat"),
            format!("{pid} ({name}) S 1 2 3 0 0 0 0 0 0 0 123 77 50 50 20 0 1 0 545\n"),
        )
        .unwrap();
        fs::write(folder.join("status"), status).unwrap();
        folder
    }

    fn list(&mut self) -> Result<Response, Error> {
        run(Request::List, &mut self.ctx)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn lists_processes_in_pid_order_with_default_tick_rate() {
    let mut scratch = Scratch::new();
    scratch.process(
        42,
        "worker ) (batch\njob",
        "Uid:\t1000\t88\t88\t88\nVmRSS:\t12 kB\n",
    );
    scratch.process(2, "kernel", "Uid:\t0\t0\t0\t0\n");
    fs::create_dir(scratch.root.join("proc/self")).unwrap();

    let response = scratch.list().unwrap();
    assert_eq!(
        response.processes,
        [
            Process {
                pid: 2,
                name: "kernel".into(),
                cpu_time_ms: 2_000,
                resident_memory_bytes: 0,
                start_time_ms: 1_700_000_005_450,
                uid: 0,
                owner: None,
            },
            Process {
                pid: 42,
                name: "worker ) (batch\njob".into(),
                cpu_time_ms: 2_000,
                resident_memory_bytes: 12_288,
                start_time_ms: 1_700_000_005_450,
                uid: 1000,
                owner: Some("ava".into()),
            }
        ]
    );
    assert!(response.warnings.is_empty());
    assert!(scratch.ctx.progress_calls >= 5);
    assert!(scratch.ctx.emitted.is_empty());
}

#[test]
fn reads_fresh_data_and_uses_configured_tick_rate() {
    let mut scratch = Scratch::new();
    scratch
        .ctx
        .settings
        .insert("ticks_per_second".into(), "250".into());
    scratch.process(10, "before", "Uid: 1000\nVmRSS: 1 kB\n");
    let first = scratch.list().unwrap();
    scratch.process(10, "after", "Uid: 1000\nVmRSS: 4 kB\n");
    let second = scratch.list().unwrap();
    assert_eq!(first.processes[0].name, "before");
    assert_eq!(second.processes[0].name, "after");
    assert_eq!(second.processes[0].resident_memory_bytes, 4096);
    assert_eq!(second.processes[0].cpu_time_ms, 800);
    assert_eq!(second.processes[0].start_time_ms, 1_700_000_002_180);
    assert_eq!(fs::read_dir(&scratch.ctx.data_dir).unwrap().count(), 0);
}

#[test]
fn reports_skipped_processes_and_bad_owner_records() {
    let mut scratch = Scratch::new();
    let missing = scratch.process(1, "gone", "Uid: 1000\n");
    fs::remove_file(missing.join("stat")).unwrap();
    let bad = scratch.process(2, "bad", "Uid: 1000\n");
    fs::write(bad.join("stat"), "2 (bad) S").unwrap();
    scratch.process(3, "bad memory", "Uid: 1000\nVmRSS: 20 MB\n");
    scratch.process(4, "good", "Uid: 1000\n");
    fs::write(
        scratch.root.join("passwd"),
        "broken\nava:x:1000:1000::/:/bin/sh\n",
    )
    .unwrap();

    let response = scratch.list().unwrap();
    assert_eq!(response.processes.len(), 1);
    assert_eq!(response.processes[0].owner.as_deref(), Some("ava"));
    assert_eq!(response.warnings.len(), 4);
    for (log, warning) in scratch.ctx.logs.iter().zip(&response.warnings) {
        assert_eq!(log.level, Level::Yellow);
        assert_eq!(&log.message, warning);
    }
    assert_eq!(scratch.ctx.logs.len(), 4);
}

#[test]
fn keeps_numeric_owner_when_passwd_is_unreadable() {
    let mut scratch = Scratch::new();
    scratch.process(1, "worker", "Uid: 1000\n");
    fs::remove_file(scratch.root.join("passwd")).unwrap();
    let response = scratch.list().unwrap();
    assert_eq!(response.processes[0].uid, 1000);
    assert_eq!(response.processes[0].owner, None);
    assert_eq!(response.warnings.len(), 1);
    assert_eq!(scratch.ctx.logs[0].level, Level::Yellow);
}

#[test]
fn rejects_invalid_settings() {
    let mut scratch = Scratch::new();
    for (name, value) in [
        ("proc_root", ""),
        ("passwd", "x\0y"),
        ("ticks_per_second", "0"),
        ("ticks_per_second", "fast"),
        ("ticks_per_second", "-1"),
    ] {
        let old = scratch.ctx.settings.insert(name.into(), value.into());
        let error = scratch.list().unwrap_err();
        assert!(
            matches!(error, Error::InvalidSetting { name: key, value: ref v }
            if key == name && v == value)
        );
        assert!(error.to_string().contains(name));
        scratch.ctx.settings.remove(name);
        if let Some(old) = old {
            scratch.ctx.settings.insert(name.into(), old);
        }
    }
}

#[test]
fn returns_read_errors_for_missing_proc_or_bad_boot_time() {
    let mut scratch = Scratch::new();
    let proc = scratch.root.join("proc");
    let stat = proc.join("stat");
    for bytes in ["cpu 1 2 3\n", "btime 18446744073709551615\n"] {
        fs::write(&stat, bytes).unwrap();
        assert!(matches!(scratch.list(), Err(Error::Read { path, source })
            if path == stat && source.kind() == io::ErrorKind::InvalidData));
    }
    fs::remove_dir_all(&proc).unwrap();
    let error = scratch.list().unwrap_err();
    assert!(matches!(error, Error::Read { ref path, .. } if *path == proc));
    assert!(std::error::Error::source(&error).is_some());
}

#[test]
fn removes_only_stale_temp_files_in_the_data_folder() {
    let mut scratch = Scratch::new();
    let old = scratch.ctx.data_dir.join(".snapshot.tmp-old");
    let young = scratch.ctx.data_dir.join(".snapshot.tmp-young");
    let other = scratch.ctx.data_dir.join("snapshot.tmp-old");
    let outside = scratch.root.join("proc/.snapshot.tmp-old");
    for file in [&old, &young, &other, &outside] {
        File::create(file).unwrap();
    }
    for file in [&old, &other, &outside] {
        File::options()
            .write(true)
            .open(file)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3_601))
            .unwrap();
    }
    scratch.list().unwrap();
    assert!(!old.exists());
    assert!(young.exists());
    assert!(other.exists());
    assert!(outside.exists());
    assert_eq!(scratch.ctx.logs.len(), 1);
    assert_eq!(scratch.ctx.logs[0].level, Level::Info);
    assert!(scratch.ctx.logs[0].message.contains(".snapshot.tmp-old"));
}

#[test]
fn returns_early_when_asked_to_stop() {
    let mut scratch = Scratch::new();
    fs::remove_dir_all(scratch.root.join("proc")).unwrap();
    scratch.ctx.stop_after_emits = Some(0);
    assert_eq!(scratch.list().unwrap(), Response::default());
}
