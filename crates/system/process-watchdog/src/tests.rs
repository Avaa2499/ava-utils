use super::*;
use au_core::{Level, TestCtx};
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime};

static SCRIPT_ACCESS: std::sync::Mutex<()> = std::sync::Mutex::new(());

const H: u64 = 3_600_000;
const T0: u64 = 10 * 24 * H;

fn locked_run(request: Request, ctx: &mut TestCtx<Response>) -> Result<Response, Error> {
    let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
    run(request, ctx)
}

struct Scratch {
    base: PathBuf,
    ctx: TestCtx<Response>,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("au-watchdog-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let ctx = TestCtx::new(base.join("process-watchdog"));
        Self { base, ctx }
    }

    fn set(mut self, name: &str, value: &str) -> Self {
        self.ctx.settings.insert(name.into(), value.into());
        self
    }

    fn job(&mut self, id: &str) -> &mut Self {
        self.ctx.job_id = id.into();
        self
    }

    fn run(&mut self, request: Request) -> Result<Response, Error> {
        locked_run(request, &mut self.ctx)
    }

    fn data(&self) -> &Path {
        &self.ctx.data_dir
    }

    /// Point every crash source at a fake inside the scratch folder.
    fn fakes(self) -> Self {
        let b = self.base.clone();
        fs::write(b.join("stat"), "cpu 1 2 3\nbtime 1000\n").unwrap();
        fs::write(b.join("kmsg"), "").unwrap();
        self.set("kernel_log", b.join("kmsg").to_str().unwrap())
            .set("boot_time_file", b.join("stat").to_str().unwrap())
            .set("coredump_dir", b.join("cores").to_str().unwrap())
            .set("crates_dir", b.to_str().unwrap())
            .set("systemctl", b.join("no-systemctl").to_str().unwrap())
    }

    fn script(&self, name: &str, body: &str) -> PathBuf {
        let path = self.base.join(name);
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn reading(pid: u64, name: &str, cpu: u64, mem: u64, start: u64) -> Reading {
    Reading {
        pid,
        name: name.into(),
        cpu_time_ms: cpu,
        resident_memory_bytes: mem,
        start_time_ms: start,
    }
}

fn record(s: &mut Scratch, job: &str, at_ms: u64, processes: Vec<Reading>) -> Response {
    s.job(job)
        .run(Request::Record { at_ms, processes })
        .unwrap()
}

fn usage(s: &mut Scratch, at_ms: u64) -> (u64, Vec<Program>) {
    match s
        .job("read")
        .run(Request::Usage { at_ms: Some(at_ms) })
        .unwrap()
    {
        Response::Usage {
            window_hours,
            programs,
        } => (window_hours, programs),
        other => panic!("{other:?}"),
    }
}

fn crashes(s: &mut Scratch, since_ms: u64) -> (Vec<Crash>, Vec<String>) {
    match s.run(Request::Crashes { since_ms }).unwrap() {
        Response::Crashes { crashes, warnings } => (crashes, warnings),
        other => panic!("{other:?}"),
    }
}

fn find<'a>(programs: &'a [Program], name: &str) -> &'a Program {
    programs.iter().find(|p| p.name == name).unwrap()
}

fn old(path: &Path, hours: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(hours * 3600))
        .unwrap();
}

#[test]
fn ten_percent_all_day_is_flagged_and_a_short_build_is_not() {
    let mut s = Scratch::new();
    let start = vec![reading(1, "daily", 0, 0, T0), reading(2, "build", 0, 0, T0)];
    assert_eq!(
        record(&mut s, "a", T0, start),
        Response::Recorded {
            programs: 2,
            processes: 2
        }
    );
    record(
        &mut s,
        "b",
        T0 + 24 * H,
        vec![
            reading(1, "daily", 8_640_000, 0, T0),
            reading(2, "build", 270_000, 0, T0),
        ],
    );
    let (hours, programs) = usage(&mut s, T0 + 24 * H);
    assert_eq!(hours, 24);
    let daily = find(&programs, "daily");
    assert!((daily.cpu_hours - 2.4).abs() < 1e-9);
    assert!(daily.flagged && !daily.expected);
    let build = find(&programs, "build");
    assert!((build.cpu_hours - 0.075).abs() < 1e-9);
    assert!(!build.flagged);
    assert_eq!(programs[0].name, "daily");
    assert!(s.ctx.progress_calls >= 4);
}

#[test]
fn a_restart_does_not_reset_the_score() {
    let mut s = Scratch::new();
    record(&mut s, "a", T0, vec![reading(1, "game", 0, 0, T0)]);
    record(
        &mut s,
        "b",
        T0 + H,
        vec![reading(1, "game", 3_600_000, 0, T0)],
    );
    record(
        &mut s,
        "c",
        T0 + 2 * H,
        vec![reading(9, "game", 1_800_000, 0, T0 + 2 * H - 3_600_000)],
    );
    let (_, programs) = usage(&mut s, T0 + 2 * H);
    assert!((find(&programs, "game").cpu_hours - 1.5).abs() < 1e-9);
}

#[test]
fn two_processes_of_one_name_add_up() {
    let mut s = Scratch::new();
    record(
        &mut s,
        "a",
        T0,
        vec![
            reading(1, "worker", 0, 0, T0),
            reading(2, "worker", 0, 0, T0),
        ],
    );
    let response = record(
        &mut s,
        "b",
        T0 + H,
        vec![
            reading(1, "worker", 1_800_000, 0, T0),
            reading(2, "worker", 1_800_000, 0, T0),
        ],
    );
    assert_eq!(
        response,
        Response::Recorded {
            programs: 1,
            processes: 2
        }
    );
    let (_, programs) = usage(&mut s, T0 + H);
    assert_eq!(programs.len(), 1);
    assert!((programs[0].cpu_hours - 1.0).abs() < 1e-9);
}

#[test]
fn memory_is_scored_in_gb_hours_and_flagged_over_its_threshold() {
    let mut s = Scratch::new().set("memory_gb_hours_threshold", "1.5");
    record(
        &mut s,
        "a",
        T0,
        vec![reading(1, "heap", 0, 2_000_000_000, T0)],
    );
    record(
        &mut s,
        "b",
        T0 + H,
        vec![reading(1, "heap", 0, 2_000_000_000, T0)],
    );
    let (_, programs) = usage(&mut s, T0 + H);
    let heap = find(&programs, "heap");
    assert!((heap.memory_gb_hours - 2.0).abs() < 1e-9);
    assert!(heap.flagged);
}

#[test]
fn cpu_threshold_setting_decides_the_flag() {
    let mut s = Scratch::new().set("cpu_hours_threshold", "0.01");
    record(&mut s, "a", T0, vec![reading(1, "p", 0, 0, T0)]);
    record(&mut s, "b", T0 + H, vec![reading(1, "p", 60_000, 0, T0)]);
    let (_, programs) = usage(&mut s, T0 + H);
    assert!(find(&programs, "p").flagged);
}

#[test]
fn the_window_setting_drops_old_samples() {
    let mut s = Scratch::new().set("window_hours", "2");
    record(&mut s, "a", T0, vec![reading(1, "p", 0, 0, T0)]);
    record(&mut s, "b", T0 + H, vec![reading(1, "p", 100, 0, T0)]);
    record(&mut s, "c", T0 + 5 * H, vec![reading(1, "p", 300, 0, T0)]);
    let (hours, programs) = usage(&mut s, T0 + 5 * H);
    assert_eq!(hours, 2);
    assert!((find(&programs, "p").cpu_hours - 200.0 / H as f64).abs() < 1e-12);
    let state = store::load_state(s.data()).unwrap();
    assert_eq!(state.samples.len(), 1, "old samples are dropped on record");
}

#[test]
fn a_gap_longer_than_the_window_adds_no_memory_time() {
    let mut s = Scratch::new().set("window_hours", "1");
    record(&mut s, "a", T0, vec![reading(1, "p", 0, 1_000_000_000, T0)]);
    record(
        &mut s,
        "b",
        T0 + 3 * H,
        vec![reading(1, "p", 0, 1_000_000_000, T0)],
    );
    let (_, programs) = usage(&mut s, T0 + 3 * H);
    assert!(programs.is_empty());
}

#[test]
fn a_first_sighting_counts_only_a_process_started_inside_the_window() {
    let mut s = Scratch::new();
    record(
        &mut s,
        "a",
        T0,
        vec![
            reading(1, "ancient", 5_000_000, 0, T0 - 100 * H),
            reading(2, "fresh", 1_800_000, 0, T0 - H),
        ],
    );
    let (_, programs) = usage(&mut s, T0);
    assert_eq!(programs.len(), 1);
    assert!((find(&programs, "fresh").cpu_hours - 0.5).abs() < 1e-9);
}

#[test]
fn a_process_that_left_is_forgotten_and_a_cpu_counter_that_dropped_restarts() {
    let mut s = Scratch::new();
    record(&mut s, "a", T0, vec![reading(1, "p", 1000, 0, T0 - 1)]);
    record(&mut s, "b", T0 + 1, vec![]);
    assert!(store::load_state(s.data()).unwrap().seen.is_empty());
    record(&mut s, "c", T0 + 2, vec![reading(1, "p", 500, 0, T0 - 1)]);
    record(&mut s, "d", T0 + 3, vec![reading(1, "p", 100, 0, T0 - 1)]);
    let state = store::load_state(s.data()).unwrap();
    let total: u64 = state.samples.iter().map(|x| x.cpu_ms).sum();
    assert_eq!(total, 1000 + 500 + 100);
}

#[test]
fn expected_programs_are_never_flagged_and_unexpect_undoes_it() {
    let mut s = Scratch::new();
    record(&mut s, "a", T0, vec![reading(1, "render", 0, 0, T0)]);
    record(
        &mut s,
        "b",
        T0 + H,
        vec![reading(1, "render", 36_000_000, 0, T0)],
    );
    assert!(find(&usage(&mut s, T0 + H).1, "render").flagged);
    assert_eq!(
        s.job("e1")
            .run(Request::Expect {
                program: "render".into()
            })
            .unwrap(),
        Response::Expected {
            program: "render".into(),
            expected: true
        }
    );
    let render = usage(&mut s, T0 + H).1;
    assert!(find(&render, "render").expected && !find(&render, "render").flagged);
    assert_eq!(
        s.job("e2")
            .run(Request::Unexpect {
                program: "render".into()
            })
            .unwrap(),
        Response::Expected {
            program: "render".into(),
            expected: false
        }
    );
    assert!(find(&usage(&mut s, T0 + H).1, "render").flagged);
}

#[test]
fn usage_without_a_time_uses_now() {
    let mut s = Scratch::new();
    let now = store::now_ms();
    record(
        &mut s,
        "a",
        now - 1000,
        vec![reading(1, "p", 0, 0, now - 1000)],
    );
    record(
        &mut s,
        "b",
        now - 500,
        vec![reading(1, "p", 360, 0, now - 1000)],
    );
    match s.job("u").run(Request::Usage { at_ms: None }).unwrap() {
        Response::Usage { programs, .. } => assert_eq!(programs.len(), 1),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_reading_older_than_the_last_is_an_error_and_changes_nothing() {
    let mut s = Scratch::new();
    record(&mut s, "a", T0, vec![reading(1, "p", 0, 0, T0)]);
    let error = s
        .job("b")
        .run(Request::Record {
            at_ms: T0 - 1,
            processes: vec![],
        })
        .unwrap_err();
    assert!(matches!(error, Error::OutOfOrder { .. }));
    assert!(error.to_string().contains("older"));
    assert_eq!(store::load_state(s.data()).unwrap().last_at_ms, T0);
}

#[test]
fn bad_program_names_and_job_ids_are_errors() {
    let mut s = Scratch::new();
    for name in ["", "a\nb", "a\0b"] {
        let request = Request::Expect {
            program: name.into(),
        };
        assert!(matches!(
            s.job("x").run(request),
            Err(Error::InvalidProgram(_))
        ));
    }
    let bad = Request::Record {
        at_ms: T0,
        processes: vec![reading(1, "", 0, 0, 0)],
    };
    assert!(matches!(s.job("x").run(bad), Err(Error::InvalidProgram(_))));
    let expect = || Request::Expect {
        program: "p".into(),
    };
    assert!(matches!(
        s.job("").run(expect()),
        Err(Error::InvalidJobId(_))
    ));
    let long = "x".repeat(101);
    let error = s.job(&long).run(expect()).unwrap_err();
    assert!(matches!(error, Error::InvalidJobId(_)));
    assert!(error.to_string().contains("job ID"));
}

#[test]
fn bad_settings_are_errors() {
    for (name, value) in [
        ("window_hours", "0"),
        ("window_hours", "x"),
        ("window_hours", "18446744073709551615"),
        ("cpu_hours_threshold", "-1"),
        ("cpu_hours_threshold", "nan"),
        ("memory_gb_hours_threshold", "lots"),
        ("job_memory_days", "-1"),
        ("job_memory_days", "18446744073709551615"),
    ] {
        let mut s = Scratch::new().set(name, value);
        let error = s.run(Request::Usage { at_ms: Some(T0) }).unwrap_err();
        match &error {
            Error::InvalidSetting { name: n, .. } => assert_eq!(*n, name),
            other => panic!("{other:?}"),
        }
        assert!(error.to_string().contains(name));
    }
}

#[test]
fn a_repeated_job_id_does_not_act_twice() {
    let mut s = Scratch::new();
    let first = record(&mut s, "same", T0, vec![reading(1, "p", 0, 0, T0)]);
    let again = s
        .job("same")
        .run(Request::Record {
            at_ms: T0 + H,
            processes: vec![reading(1, "p", 3_600_000, 0, T0)],
        })
        .unwrap();
    assert_eq!(first, again);
    let state = store::load_state(s.data()).unwrap();
    assert_eq!(state.last_at_ms, T0);
    assert!(state.samples.is_empty());
    let expect = Request::Expect {
        program: "p".into(),
    };
    let reply = s.job("e").run(expect.clone()).unwrap();
    let unexpect = Request::Unexpect {
        program: "p".into(),
    };
    assert_eq!(s.job("e").run(unexpect).unwrap(), reply);
    assert!(store::load_state(s.data()).unwrap().expected.contains("p"));
}

#[test]
fn a_repeat_after_a_crash_between_state_and_reply_still_does_not_act_twice() {
    let mut s = Scratch::new();
    let first = record(&mut s, "same", T0, vec![reading(1, "p", 0, 0, T0)]);
    for entry in fs::read_dir(s.data().join("jobs")).unwrap() {
        let name = entry.unwrap().path();
        if name.extension().is_some_and(|e| e == "json") {
            fs::remove_file(name).unwrap();
        }
    }
    let again = s
        .job("same")
        .run(Request::Record {
            at_ms: T0 + H,
            processes: vec![reading(1, "p", 3_600_000, 0, T0)],
        })
        .unwrap();
    assert_eq!(first, again);
    assert_eq!(store::load_state(s.data()).unwrap().last_at_ms, T0);
}

#[test]
fn read_only_commands_are_always_fresh() {
    let mut s = Scratch::new().fakes();
    record(&mut s, "a", T0, vec![reading(1, "p", 0, 0, T0)]);
    let before = s
        .job("same")
        .run(Request::Usage { at_ms: Some(T0) })
        .unwrap();
    record(&mut s, "b", T0 + 1, vec![reading(1, "p", 360, 0, T0)]);
    let after = s
        .job("same")
        .run(Request::Usage {
            at_ms: Some(T0 + 1),
        })
        .unwrap();
    assert_ne!(before, after);
    fs::write(s.base.join("kmsg"), "").unwrap();
    assert!(crashes(&mut s, 0).0.is_empty());
    fs::write(
        s.base.join("kmsg"),
        "6,1,1000000,-;a[1]: segfault at 0 ip 0 sp 0 error 4\n",
    )
    .unwrap();
    assert_eq!(crashes(&mut s, 0).0.len(), 1);
}

#[test]
fn old_temp_files_are_deleted_and_logged_and_new_ones_kept() {
    let mut s = Scratch::new();
    s.run(Request::Usage { at_ms: Some(T0) }).unwrap();
    let jobs = s.data().join("jobs");
    let stale = [
        s.data().join(".state.json.tmp-1-1"),
        jobs.join(".abc.json.tmp-9-9"),
    ];
    let fresh = s.data().join(".state.json.tmp-1-2");
    let other = s.data().join(".hidden");
    for path in stale.iter().chain([&fresh, &other]) {
        fs::write(path, "x").unwrap();
    }
    for path in &stale {
        old(path, 2);
    }
    s.ctx.logs.clear();
    s.run(Request::Usage { at_ms: Some(T0) }).unwrap();
    assert!(stale.iter().all(|p| !p.exists()));
    assert!(fresh.exists() && other.exists());
    let infos = s.ctx.logs.iter().filter(|l| l.level == Level::Info).count();
    assert_eq!(infos, 2);
}

#[test]
fn job_replies_are_pruned_after_job_memory_days() {
    let mut s = Scratch::new().set("job_memory_days", "7");
    record(&mut s, "a", T0, vec![]);
    record(&mut s, "b", T0, vec![]);
    let key = store::job_key("a").unwrap();
    let path = s.data().join("jobs").join(format!("{key}.json"));
    old(&path, 24 * 8);
    s.run(Request::Usage { at_ms: Some(T0) }).unwrap();
    assert!(!path.exists());
    let kept = store::job_key("b").unwrap();
    assert!(s.data().join("jobs").join(format!("{kept}.json")).exists());
}

#[test]
fn applied_job_ids_expire_with_the_job_memory() {
    let mut s = Scratch::new().set("job_memory_days", "0");
    record(&mut s, "a", T0, vec![reading(1, "p", 0, 0, T0)]);
    let state = store::load_state(s.data()).unwrap();
    assert_eq!(state.applied.len(), 1);
    std::thread::sleep(Duration::from_millis(5));
    record(&mut s, "b", T0 + 1, vec![]);
    let state = store::load_state(s.data()).unwrap();
    assert_eq!(state.applied.len(), 1);
    assert!(state.applied.contains_key(&store::job_key("b").unwrap()));
}

#[test]
fn a_corrupt_state_file_is_an_error_not_a_reset() {
    let mut s = Scratch::new();
    fs::create_dir_all(s.data()).unwrap();
    fs::write(s.data().join("state.json"), "{nope").unwrap();
    let error = s.run(Request::Usage { at_ms: Some(T0) }).unwrap_err();
    assert!(matches!(error, Error::CorruptState(_)));
    assert!(error.to_string().contains("state.json"));
}

#[test]
fn io_errors_come_back_as_errors() {
    let mut s = Scratch::new();
    fs::create_dir_all(s.data()).unwrap();
    fs::write(s.data().join("jobs"), "not a folder").unwrap();
    let error = s.run(Request::Usage { at_ms: Some(T0) }).unwrap_err();
    assert!(matches!(error, Error::Io(_)));
    assert!(std::error::Error::source(&error).is_some());
}

#[test]
fn a_process_lister_reading_with_extra_fields_is_accepted() {
    let json = r#"{"pid":1,"name":"x","cpu_time_ms":2,"resident_memory_bytes":3,
        "start_time_ms":4,"uid":0,"owner":"root"}"#;
    let parsed: Reading = serde_json::from_str(json).unwrap();
    assert_eq!(parsed, reading(1, "x", 2, 3, 4));
}

#[test]
fn kernel_messages_give_segfaults_traps_and_oom_kills() {
    let mut s = Scratch::new().fakes();
    fs::write(
        s.base.join("kmsg"),
        "6,100,5000000,-;prog[123]: segfault at 0 ip 0000 sp 0000 error 4 in prog[400000+1000]\n \
SUBSYSTEM=x\n\
4,101,6000000,-;traps: other[77] trap invalid opcode ip:1 sp:2 error:0 in other[1+1]\n\
3,102,7000000,-;Out of memory: Killed process 55 (big thing) total-vm:1kB\n\
6,103,8000000,-;unrelated message\n\
garbage\n\
6,1,soon,-;prog[1]: segfault at 0\n\
6,104,9000000,-;[1]: segfault at 0\n\
6,105,9000000,-;prog[x]: segfault at 0\n",
    )
    .unwrap();
    let (found, warnings) = crashes(&mut s, 0);
    assert!(warnings.is_empty(), "{warnings:?}");
    let got: Vec<_> = found
        .iter()
        .map(|c| (c.program.as_str(), c.pid, c.time_ms, c.kind.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("prog", Some(123), 1_005_000, "segfault"),
            ("other", Some(77), 1_006_000, "trap"),
            ("big thing", Some(55), 1_007_000, "oom-kill"),
        ]
    );
    assert!(found.iter().all(|c| c.source == "kernel"));
    assert!(found[0].detail.contains("segfault at"));
    assert_eq!(crashes(&mut s, 1_006_000).0.len(), 2);
    assert!(s.ctx.progress_calls > 0);
}

#[test]
fn kernel_log_without_a_boot_time_is_skipped_with_a_warning() {
    let mut s = Scratch::new().fakes();
    fs::write(
        s.base.join("kmsg"),
        "6,100,5000000,-;prog[123]: segfault at 0\n",
    )
    .unwrap();
    for text in ["cpu 1\n", "btime soon\n"] {
        fs::write(s.base.join("stat"), text).unwrap();
        s.ctx.logs.clear();
        let (found, warnings) = crashes(&mut s, 0);
        assert!(found.is_empty());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("no boot time"));
        assert_eq!(s.ctx.logs[0].level, Level::Yellow);
    }
    fs::remove_file(s.base.join("stat")).unwrap();
    assert_eq!(crashes(&mut s, 0).1.len(), 1);
}

#[test]
fn an_unreadable_kernel_log_is_a_warning_and_a_missing_one_is_silent() {
    let mut s = Scratch::new().fakes();
    fs::remove_file(s.base.join("kmsg")).unwrap();
    assert!(crashes(&mut s, 0).1.is_empty());
    fs::create_dir(s.base.join("kmsg")).unwrap();
    let (found, warnings) = crashes(&mut s, 0);
    assert!(found.is_empty());
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("kernel log"));
}

#[test]
fn core_dump_names_give_program_pid_and_time() {
    let mut s = Scratch::new().fakes();
    let cores = s.base.join("cores");
    fs::create_dir(&cores).unwrap();
    for name in [
        "core.my.prog.1000.abcdef.321.1700000000123456.zst",
        "core.plain.0.boot.5.2000000",
        "core.lz.0.boot.6.3000000.lz4",
        "core.xz.0.boot.7.4000000.xz",
        ".#core.temp.0.boot.8.5000000",
        "core.short.1",
        "core.bad.0.boot.x.5000000",
        "core.bad.0.boot.1.y",
        "notes.txt",
    ] {
        fs::write(cores.join(name), "").unwrap();
    }
    let (found, warnings) = crashes(&mut s, 0);
    assert!(warnings.is_empty());
    let got: Vec<_> = found
        .iter()
        .map(|c| (c.program.as_str(), c.pid, c.time_ms))
        .collect();
    assert_eq!(
        got,
        vec![
            ("plain", Some(5), 2000),
            ("lz", Some(6), 3000),
            ("xz", Some(7), 4000),
            ("my.prog", Some(321), 1_700_000_000_123),
        ]
    );
    assert!(found.iter().all(|c| c.source == "coredump"));
    assert_eq!(crashes(&mut s, 3500).0.len(), 2);
}

#[test]
fn crate_crash_records_give_one_crash_per_line() {
    let mut s = Scratch::new().fakes();
    let run_dir = s.base.join("clock").join("run");
    fs::create_dir_all(&run_dir).unwrap();
    fs::write(run_dir.join("crashes"), "1000\n3000\nnot a number\n\n").unwrap();
    fs::create_dir_all(s.base.join("empty")).unwrap();
    fs::write(s.base.join("loose-file"), "x").unwrap();
    let (found, warnings) = crashes(&mut s, 0);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].program, "clock");
    assert_eq!(found[0].pid, None);
    assert_eq!(found[0].source, "crate");
    assert_eq!(found[0].kind, "crash-record");
    assert_eq!(crashes(&mut s, 2000).0.len(), 1);
}

#[test]
fn the_crates_folder_defaults_to_the_install_folder() {
    let mut s = Scratch::new().fakes();
    s.ctx.settings.remove("crates_dir");
    let run_dir = s.base.join("notes").join("run");
    fs::create_dir_all(&run_dir).unwrap();
    fs::write(run_dir.join("crashes"), "42\n").unwrap();
    let (found, _) = crashes(&mut s, 0);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].program, "notes");
}

#[test]
fn systemd_failed_units_are_a_second_source() {
    let mut s = Scratch::new().fakes();
    let tool = s.script(
        "systemctl",
        r#"case "$1" in
list-units) echo "bad.service loaded failed failed Bad thing"; echo "worse.service loaded failed failed W";;
show) case "$2" in bad.service) echo 9000000;; *) echo 0;; esac;;
esac"#,
    );
    s = s.set("systemctl", tool.to_str().unwrap());
    let (found, warnings) = crashes(&mut s, 0);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].program, "bad");
    assert_eq!(found[0].source, "systemd");
    assert_eq!(found[0].kind, "unit-failed");
    assert_eq!(found[0].time_ms, 1_009_000);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("worse.service"));
}

#[test]
fn systemd_with_nothing_failed_or_missing_adds_nothing() {
    let mut s = Scratch::new().fakes();
    assert!(crashes(&mut s, 0).1.is_empty());
    let tool = s.script("systemctl", "exit 0");
    s = s.set("systemctl", tool.to_str().unwrap());
    let (found, warnings) = crashes(&mut s, 0);
    assert!(found.is_empty() && warnings.is_empty());
}

#[test]
fn systemd_failing_or_without_a_boot_time_is_a_warning() {
    let mut s = Scratch::new().fakes();
    let tool = s.script("systemctl", "exit 3");
    s = s.set("systemctl", tool.to_str().unwrap());
    let (_, warnings) = crashes(&mut s, 0);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("list-units failed"));
    let tool = s.script("systemctl", "echo 'bad.service loaded failed failed x'");
    s = s.set("systemctl", tool.to_str().unwrap());
    fs::remove_file(s.base.join("stat")).unwrap();
    let (found, warnings) = crashes(&mut s, 0);
    assert!(found.is_empty());
    assert!(warnings.iter().any(|w| w.contains("failed units skipped")));
}

#[test]
fn crashes_from_every_source_are_sorted_by_time() {
    let mut s = Scratch::new().fakes();
    fs::write(s.base.join("kmsg"), "6,1,5000000,-;k[1]: segfault at 0\n").unwrap();
    fs::create_dir_all(s.base.join("cores")).unwrap();
    fs::write(s.base.join("cores").join("core.c.0.b.2.2000000"), "").unwrap();
    let run_dir = s.base.join("zed").join("run");
    fs::create_dir_all(&run_dir).unwrap();
    fs::write(run_dir.join("crashes"), "3000000\n").unwrap();
    let (found, _) = crashes(&mut s, 0);
    let times: Vec<u64> = found.iter().map(|c| c.time_ms).collect();
    assert_eq!(times, vec![2000, 1_005_000, 3_000_000]);
}

#[test]
fn crashes_returns_early_when_stopping() {
    let mut s = Scratch::new().fakes();
    fs::create_dir_all(s.base.join("cores")).unwrap();
    fs::write(s.base.join("cores").join("core.c.0.b.2.2000000"), "").unwrap();
    s.ctx.stop_after_emits = Some(0);
    let (found, warnings) = crashes(&mut s, 0);
    assert!(found.is_empty());
    assert!(warnings.iter().any(|w| w.contains("stopped early")));
}

#[test]
fn no_crash_source_at_all_is_an_empty_answer() {
    let mut s = Scratch::new().fakes();
    let (found, warnings) = crashes(&mut s, 0);
    assert!(found.is_empty() && warnings.is_empty());
    s.ctx.settings.remove("crates_dir");
    s.ctx.data_dir = PathBuf::from("/");
    let Ok(Response::Crashes { warnings, .. }) = find_crashes(&mut s.ctx, 0) else {
        panic!("no answer");
    };
    assert!(warnings.iter().any(|w| w.contains("install folder")));
}

#[test]
fn stops_while_waiting_for_the_lock() {
    let mut s = Scratch::new();
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(s.data().join(".lock"))
        .unwrap();
    lock.lock().unwrap();
    s.ctx.stop_after_emits = Some(0);
    let start = Instant::now();
    assert!(matches!(
        s.run(Request::Usage { at_ms: Some(T0) }),
        Err(Error::Stopped)
    ));
    assert!(start.elapsed() < Duration::from_secs(2));
    drop(lock);
}
