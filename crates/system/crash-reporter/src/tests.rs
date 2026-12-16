use super::*;
use au_core::TestCtx;
use std::fs::{File, FileTimes};
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime};

static SCRIPT_ACCESS: Mutex<()> = Mutex::new(());

struct Fixture {
    dir: PathBuf,
    ctx: TestCtx<Response>,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "au-crash-reporter-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("syslog")).unwrap();
        fs::create_dir(dir.join("cores")).unwrap();
        let mut ctx = TestCtx::new(dir.join("data"));
        for (setting, file) in [
            ("log_dir", "syslog"),
            ("crate_logs_dir", "crate-logs"),
            ("coredump_dir", "cores"),
            ("dmesg_path", "dmesg"),
            ("journalctl_path", "journal"),
        ] {
            ctx = ctx.with_setting(setting, dir.join(file).to_str().unwrap());
        }
        let fixture = Self { dir, ctx };
        fixture.script("dmesg", "#!/bin/sh\n");
        fixture
    }

    fn script(&self, name: &str, text: &str) {
        let _access = SCRIPT_ACCESS.lock().unwrap();
        let file = self.dir.join(name);
        fs::write(&file, text).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn run(&mut self, signal: Signal) -> Result<Response, Error> {
        let _access = SCRIPT_ACCESS.lock().unwrap();
        run(Request::Report { signal }, &mut self.ctx)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

fn crash(time_ms: u64) -> Signal {
    Signal::Crash(Crash {
        program: "demo".into(),
        pid: Some(42),
        time_ms,
        source: "crate".into(),
        kind: "segfault".into(),
        detail: "process exited".into(),
    })
}

#[test]
fn attaches_matching_kernel_core_and_logs() {
    let mut fixture = Fixture::new();
    fixture.script("dmesg", "#!/bin/sh\nprintf '%s\\n' 'kern :err : 1970-01-01T00:01:00+00:00 demo[42]: segfault at 0' 'kern :err : 1970-01-01T00:01:00+00:00 demo[99]: segfault at 0'\n");
    fs::write(
        fixture
            .dir
            .join("cores/core.demo.1000.boot.42.60000000.zst"),
        "",
    )
    .unwrap();
    fs::write(
        fixture.dir.join("syslog/syslog"),
        concat!(
            "<34>1 1970-01-01T00:00:40Z host demo 42 id - before\n",
            "<34>1 1970-01-01T00:00:20Z host demo 42 id - too old\n",
            "<34>1 1970-01-01T00:01:02Z host demo 42 id - after\n",
            "<34>1 1970-01-01T00:00:40Z host other 42 id - unrelated\n",
        ),
    )
    .unwrap();

    let response = fixture.run(crash(60_000)).unwrap();
    let report = response.report;
    assert_eq!(
        report.kernel_message.as_deref(),
        Some("demo[42]: segfault at 0")
    );
    assert!(report.core_dumped);
    assert_eq!(report.logs.len(), 1);
    assert_eq!(report.logs[0].message, "before");
    assert!(response.warnings.is_empty());
    assert!(fixture.ctx.progress_calls > 4);
    assert!(response.report_path.is_file());
    assert!(fixture.ctx.logs.iter().any(|l| l.level == Level::Info));
}

#[test]
fn systemd_and_saved_core_produce_the_same_report() {
    let mut fixture = Fixture::new();
    fs::write(fixture.dir.join("cores/core.demo.42.60"), "").unwrap();
    let primary = fixture.run(crash(60_000)).unwrap().report;
    fs::remove_dir_all(fixture.dir.join("cores")).unwrap();
    fs::remove_dir_all(fixture.ctx.data_dir.join("reports")).unwrap();
    fixture.script("journal", r#"#!/bin/sh
printf '%s\n' '{"__REALTIME_TIMESTAMP":"60000000","SYSLOG_IDENTIFIER":"systemd-coredump","MESSAGE":"Process 99 (demo) of user 1000 dumped core."}' '{"__REALTIME_TIMESTAMP":"60200000","SYSLOG_IDENTIFIER":"systemd-coredump","MESSAGE":"Process 42 (demo) of user 1000 dumped core."}'
"#);
    fixture.ctx.job_id = "secondary".into();
    assert_eq!(fixture.run(crash(60_000)).unwrap().report, primary);
}

#[test]
fn replays_job_and_counts_distinct_events_in_one_report() {
    let mut fixture = Fixture::new();
    let first = fixture.run(crash(60_000)).unwrap();
    let bytes = fs::read(&first.report_path).unwrap();
    assert_eq!(fixture.run(crash(70_000)).unwrap(), first);
    assert_eq!(fs::read(&first.report_path).unwrap(), bytes);

    fixture.ctx.job_id = "duplicate-event".into();
    assert_eq!(fixture.run(crash(60_000)).unwrap(), first);
    fixture.ctx.job_id = "next-event".into();
    let next = fixture.run(crash(70_000)).unwrap();
    assert_eq!(next.report_path, first.report_path);
    assert_eq!(next.report.occurrences, 2);
    assert_eq!(next.report.time_ms, 70_000);

    fixture.ctx.job_id = "older-event".into();
    let older = fixture.run(crash(50_000)).unwrap();
    assert_eq!(older.report.occurrences, 3);
    assert_eq!(older.report.first_time_ms, 50_000);
    assert_eq!(older.report.time_ms, 70_000);
    assert_eq!(
        fs::read_dir(fixture.ctx.data_dir.join("reports"))
            .unwrap()
            .count(),
        1
    );
    fixture.ctx.job_id = "job-1".into();
    assert_eq!(fixture.run(crash(80_000)).unwrap(), first);
}

#[test]
fn resumes_after_the_report_was_published() {
    let mut fixture = Fixture::new();
    let reply = fixture.run(crash(60_000)).unwrap();
    let job = format!("job-{}.json", key(&["job-1"]));
    let jobs = fixture.ctx.data_dir.join("jobs");
    let pending = serde_json::json!({ "job": job, "events": [[60000, 42]], "reply": reply });
    fs::write(jobs.join(".pending"), pending.to_string()).unwrap();
    fs::remove_file(jobs.join(job)).unwrap();
    assert_eq!(fixture.run(crash(70_000)).unwrap(), reply);
    assert!(!jobs.join(".pending").exists());
    fixture.ctx.job_id = "new".into();
    assert_eq!(fixture.run(crash(70_000)).unwrap().report.occurrences, 2);
}

fn age(path: &Path, seconds: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(seconds)))
        .unwrap();
}

#[test]
fn removes_old_temps_and_expires_job_replies() {
    let mut fixture = Fixture::new();
    fixture
        .ctx
        .settings
        .insert("job_memory_days".into(), "1".into());
    let first = fixture.run(crash(60_000)).unwrap();
    let data = &fixture.ctx.data_dir;
    let old: Vec<_> = ["", "jobs", "reports", "logs", "run"]
        .map(|dir| {
            let dir = data.join(dir);
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join(".file.tmp-old");
            fs::write(&path, "").unwrap();
            age(&path, 3601);
            path
        })
        .into();
    let fresh = data.join(".file.tmp-fresh");
    fs::write(&fresh, "").unwrap();
    let job = data
        .join("jobs")
        .join(format!("job-{}.json", key(&["job-1"])));
    age(&job, 86_401);

    let second = fixture.run(crash(70_000)).unwrap();
    assert_ne!(second, first);
    assert_eq!(second.report.occurrences, 2);
    assert!(old.iter().all(|path| !path.exists()));
    assert!(fresh.exists());
    assert_eq!(
        fixture
            .ctx
            .logs
            .iter()
            .filter(|l| l.level == Level::Info && l.message.contains("Removed old temp"))
            .count(),
        5
    );
}

#[test]
fn runtime_error_keeps_a_report_when_sources_fail() {
    let mut fixture = Fixture::new();
    fs::remove_dir(fixture.dir.join("syslog")).unwrap();
    fixture.script("dmesg", "#!/bin/sh\nexit 1\n");
    let reply = fixture
        .run(Signal::RuntimeError {
            program: "worker".into(),
            time_ms: 60_000,
            detail: "still working stopped".into(),
        })
        .unwrap();
    assert_eq!(reply.report.kind, "runtime-error");
    assert_eq!(reply.report.detail, "still working stopped");
    assert_eq!(reply.report.pid, None);
    assert!(!reply.report.core_dumped);
    assert_eq!(reply.warnings.len(), 2);
    assert_eq!(
        fixture
            .ctx
            .logs
            .iter()
            .filter(|line| line.level == Level::Yellow)
            .count(),
        2
    );
}

#[test]
fn rejects_bad_settings_and_signals() {
    let mut fixture = Fixture::new();
    for name in [
        "log_dir",
        "dmesg_path",
        "journalctl_path",
        "coredump_dir",
        "crate_logs_dir",
        "job_memory_days",
    ] {
        let old = fixture.ctx.settings.insert(name.into(), "invalid".into());
        assert!(
            matches!(fixture.run(crash(60_000)), Err(Error::InvalidSetting { name: found, .. }) if found == name)
        );
        fixture.ctx.settings.remove(name);
        if let Some(old) = old {
            fixture.ctx.settings.insert(name.into(), old);
        }
    }
    assert!(matches!(
        fixture.run(crash(u64::MAX)),
        Err(Error::InvalidSignal)
    ));
    assert!(
        !fixture
            .ctx
            .data_dir
            .join("reports")
            .read_dir()
            .unwrap()
            .any(|_| true)
    );
}

#[test]
fn reports_storage_errors_and_stops_before_writing() {
    let mut fixture = Fixture::new();
    fixture.ctx.stop_after_emits = Some(0);
    assert!(matches!(fixture.run(crash(60_000)), Err(Error::Stopped)));
    fixture.ctx.stop_after_emits = None;
    let record = fixture
        .ctx
        .data_dir
        .join("reports")
        .join(format!("{}.json", key(&["demo", "segfault"])));
    fs::write(&record, "not JSON").unwrap();
    assert!(matches!(fixture.run(crash(60_000)), Err(Error::Record(_))));
    fs::remove_file(record).unwrap();
    fs::remove_dir(fixture.ctx.data_dir.join("reports")).unwrap();
    fs::write(fixture.ctx.data_dir.join("reports"), "").unwrap();
    assert!(matches!(fixture.run(crash(60_000)), Err(Error::Io(_))));
}

#[test]
fn attaches_rotated_logs_from_the_crashed_crate() {
    let mut fixture = Fixture::new();
    let dir = fixture.dir.join("crate-logs/demo/logs");
    fs::create_dir_all(&dir).unwrap();
    let time = jiff::ZonedDateTime::now()
        .checked_sub(jiff::Span::new().seconds(1))
        .unwrap();
    let time = time.strftime("%Y-%m-%d %H:%M:%S");
    fs::write(dir.join("demo.log.1"), format!("{time} info demo: first\n")).unwrap();
    fs::write(
        dir.join("demo.log"),
        format!("{time}.123 red demo: second\n"),
    )
    .unwrap();
    let reply = fixture
        .run(crash(
            u64::try_from(jiff::Timestamp::now().as_millisecond()).unwrap(),
        ))
        .unwrap();
    let messages: Vec<_> = reply
        .report
        .logs
        .iter()
        .map(|line| line.message.as_str())
        .collect();
    assert_eq!(messages, ["first", "second"]);
    assert_eq!(
        reply.report.logs[1].time_ms - reply.report.logs[0].time_ms,
        123
    );
}

#[test]
fn stops_while_waiting_for_the_lock() {
    let mut fixture = Fixture::new();
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(fixture.ctx.data_dir.join(".lock"))
        .unwrap();
    lock.lock().unwrap();
    fixture.ctx.stop_after_emits = Some(0);
    let start = Instant::now();
    assert!(matches!(fixture.run(crash(60_000)), Err(Error::Stopped)));
    assert!(start.elapsed() < Duration::from_secs(2));
    drop(lock);
}
