use super::*;
use au_core::TestCtx;
use std::fs::{self, File};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("au-clock-{}-{sequence}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(TestCtx::new(path).with_setting("time_zone", "UTC")),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn call(&mut self, id: &str, request: Request) -> Result<Response, Error> {
        self.0.job_id = id.into();
        run(request, &mut self.0)
    }

    fn add(&mut self, job: &str, expression: &str, missed: Missed) -> u64 {
        let response = self
            .call(
                job,
                Request::Add {
                    schedule: expression.into(),
                    missed,
                },
            )
            .unwrap();
        let ResultKind::Added(schedule) = response.result else {
            panic!("expected added schedule")
        };
        schedule.id
    }

    fn store(&self) -> store::Store {
        store::Store::new(&self.0.data_dir).unwrap()
    }

    fn list(&mut self, request: Request) -> Vec<Schedule> {
        let ResultKind::Listed(schedules) = self.call("list", request).unwrap().result else {
            panic!("expected schedule list");
        };
        schedules
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
}

#[test]
fn persists_every_rule_and_lists_in_id_order() {
    let mut scratch = Scratch::new();
    let expressions = [
        "every day at 08:00",
        "every 5 minutes",
        "once at 15:30 tomorrow",
    ];
    for expression in expressions {
        scratch.add(expression, expression, Missed::default());
    }
    scratch.0 = TestCtx::new(&scratch.0.data_dir);
    let schedules = scratch.list(Request::List);
    assert_eq!(
        schedules
            .iter()
            .map(|schedule| schedule.expression.as_str())
            .collect::<Vec<_>>(),
        expressions
    );
    assert!(
        schedules
            .iter()
            .all(|schedule| schedule.last.is_none() && schedule.missed == Missed::Skip)
    );
    assert!(scratch.list(Request::Failed).is_empty());
    assert!(scratch.0.progress_calls >= 3);
}

#[test]
fn replays_add_after_removal_and_replays_remove() {
    let mut scratch = Scratch::new();
    let add = || Request::Add {
        schedule: "every 1 minute".into(),
        missed: Missed::default(),
    };
    let added = scratch.call("../same", add()).unwrap();
    let ResultKind::Added(schedule) = &added.result else {
        panic!("expected added schedule")
    };
    let id = schedule.id;
    let removed = scratch.call("remove", Request::Remove { id }).unwrap();
    scratch.0 = TestCtx::new(&scratch.0.data_dir).with_setting("time_zone", "UTC");
    assert_eq!(scratch.call("../same", add()).unwrap(), added);
    assert_eq!(
        scratch.call("remove", Request::Remove { id }).unwrap(),
        removed
    );
    assert!(scratch.list(Request::List).is_empty());
    assert!(scratch.0.logs.is_empty());
    assert!(
        matches!(scratch.call("new-remove", Request::Remove { id }), Err(Error::NotFound(actual)) if actual == id)
    );
}

#[test]
fn validates_syntax_and_ranges() {
    let mut scratch = Scratch::new();
    for schedule in [
        "every day at 8:00",
        "every day at 24:00",
        "once at 15:60 tomorrow",
        "every 0 minutes",
        "every -1 minutes",
        "every 9223372036854775807 minutes",
        "once at 15:30 today",
    ] {
        let result = scratch.call(
            "bad",
            Request::Add {
                schedule: schedule.into(),
                missed: Missed::Skip,
            },
        );
        assert!(
            matches!(result, Err(Error::InvalidSchedule(_))),
            "{schedule:?}: {result:?}"
        );
    }
    assert!(matches!(
        scratch.call(
            "range",
            Request::Add {
                schedule: "every 10000000000 minutes".into(),
                missed: Missed::Skip
            }
        ),
        Err(Error::Time(_))
    ));
    let store = scratch.store();
    store
        .write(&store::State {
            next_id: u64::MAX,
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        scratch.call(
            "range",
            Request::Add {
                schedule: "every 1 minute".into(),
                missed: Missed::Skip
            }
        ),
        Err(Error::OutOfRange)
    ));
}

#[test]
fn rejects_invalid_settings() {
    let mut scratch = Scratch::new();
    for value in ["-1", "NaN", "9223372036854775807"] {
        scratch
            .0
            .settings
            .insert("job_memory_days".into(), value.into());
        assert!(matches!(
            scratch.call("list", Request::List),
            Err(Error::InvalidSetting {
                name: "job_memory_days",
                ..
            })
        ));
    }
    scratch.0.settings.remove("job_memory_days");
    scratch
        .0
        .settings
        .insert("time_zone".into(), "Bad/Zone".into());
    assert!(matches!(
        scratch.call("list", Request::List),
        Err(Error::InvalidSetting {
            name: "time_zone",
            ..
        })
    ));
}

#[test]
fn prunes_old_job_replies_using_the_setting() {
    let mut scratch = Scratch::new();
    let first = scratch.add("old", "every 5 minutes", Missed::Skip);
    let young = scratch.add("young", "every 10 minutes", Missed::Skip);
    let store = scratch.store();
    let mut state = store.read().unwrap();
    state.jobs.get_mut("old").unwrap().finished_ms -= 3 * 86_400_000;
    state.jobs.get_mut("young").unwrap().finished_ms -= 86_400_000;
    store.write(&state).unwrap();
    scratch
        .0
        .settings
        .insert("job_memory_days".into(), "2".into());
    assert_eq!(scratch.list(Request::List).len(), 2);
    assert_ne!(scratch.add("old", "every 5 minutes", Missed::Skip), first);
    assert_eq!(
        scratch.add("young", "every 10 minutes", Missed::Skip),
        young
    );
}

#[test]
fn cleans_stale_temps_in_both_folders() {
    let mut scratch = Scratch::new();
    let store = scratch.store();
    let old_root = scratch.0.data_dir.join(".state.tmp-root");
    let old_job = store.jobs.join(".state.json.tmp-crash");
    let young = store.jobs.join(".state.json.tmp-young");
    let unrelated = store.jobs.join("state.tmp-other");
    for path in [&old_root, &old_job, &unrelated] {
        File::create(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3601))
            .unwrap();
    }
    File::create(&young).unwrap();
    scratch.call("list", Request::List).unwrap();
    assert!(!old_root.exists() && !old_job.exists());
    assert!(young.exists() && unrelated.exists());
    assert_eq!(scratch.0.logs.len(), 2);
    assert!(scratch.0.logs.iter().all(|log| log.level == Level::Info));
}

#[test]
fn reports_corrupt_state_and_storage_errors() {
    let mut scratch = Scratch::new();
    let jobs = scratch.store().jobs;
    let path = jobs.join(store::STATE_FILE);
    fs::write(&path, b"{broken").unwrap();
    assert!(matches!(
        scratch.call("list", Request::List),
        Err(Error::State(_))
    ));
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(matches!(
        scratch.call("list", Request::List),
        Err(Error::Io(_))
    ));
}

#[test]
fn daily_wall_time_survives_daylight_saving_changes() {
    let mut scratch = Scratch::new();
    scratch
        .0
        .settings
        .insert("time_zone".into(), "Europe/London".into());
    let id = scratch.add("daily", "every day at 08:00", Missed::Every);
    let store = scratch.store();
    let mut state = store.read().unwrap();
    let entry = state.schedules.get_mut(&id).unwrap();
    let millis = |value: &str| value.parse::<Timestamp>().unwrap().as_millisecond();
    let tz = time_zone(&entry.zone).unwrap();
    entry.cursor_ms = millis("2026-03-28T07:00:00Z");
    assert_eq!(
        entry.next(&tz).unwrap(),
        Some(millis("2026-03-28T08:00:00Z"))
    );
    entry.cursor_ms = millis("2026-03-28T08:00:00Z");
    assert_eq!(
        entry.next(&tz).unwrap(),
        Some(millis("2026-03-29T07:00:00Z"))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn listens_with_each_missed_policy_and_persists_results() {
    let mut scratch = Scratch::new();
    let every = scratch.add("every", "every 1 minute", Missed::Every);
    let once = scratch.add("once", "every 1 minute", Missed::Once);
    let skip = scratch.add("skip", "every 1 minute", Missed::Skip);
    let store = scratch.store();
    let mut state = store.read().unwrap();
    let anchor = Timestamp::now().as_millisecond() - 150_000;
    for entry in state.schedules.values_mut() {
        entry.cursor_ms = anchor;
    }
    store.write(&state).unwrap();
    scratch.0.stop_after_emits = Some(3);
    let stopped = scratch.call("listen", Request::Listen).unwrap();
    assert_eq!(stopped.result, ResultKind::Stopped);
    assert_eq!(
        stopped.warnings,
        [format!("Skipped missed ticks for schedule {skip}")]
    );
    assert_eq!(
        scratch
            .0
            .emitted
            .iter()
            .map(|response| response.result.clone())
            .collect::<Vec<_>>(),
        [
            ResultKind::Tick {
                id: every,
                due_ms: anchor + 60_000
            },
            ResultKind::Tick {
                id: every,
                due_ms: anchor + 120_000
            },
            ResultKind::Tick {
                id: once,
                due_ms: anchor + 120_000
            },
        ],
    );
    scratch.0.stop_after_emits = None;
    let schedules = scratch.list(Request::List);
    assert_eq!(
        schedules[0].last,
        Some(RunResult {
            due_ms: anchor + 120_000,
            passed: true
        })
    );
    assert_eq!(schedules[1].last, schedules[0].last);
    assert_eq!(schedules[2].last, None);
    assert_eq!(
        store.read().unwrap().schedules[&skip].cursor_ms,
        anchor + 120_000
    );
}

/// A `TestCtx` whose `emit` tries the store lock without blocking and records the result.
struct LockProbeCtx {
    inner: TestCtx<Response>,
    lock: File,
    got_lock: Option<bool>,
}

impl Ctx<Response> for LockProbeCtx {
    fn progress(&mut self) {
        self.inner.progress();
    }

    fn setting(&self, name: &str) -> Option<String> {
        self.inner.setting(name)
    }

    fn log(&mut self, level: Level, message: &str) {
        self.inner.log(level, message);
    }

    fn data_dir(&self) -> &std::path::Path {
        self.inner.data_dir()
    }

    fn emit(&mut self, result: Response) {
        let got = self.lock.try_lock().is_ok();
        self.got_lock = Some(got);
        if got {
            self.lock.unlock().unwrap();
        }
        self.inner.emit(result);
    }

    fn job_id(&self) -> &str {
        self.inner.job_id()
    }

    fn stopping(&self) -> bool {
        self.inner.stopping()
    }
}

#[cfg(target_os = "linux")]
#[test]
fn emit_runs_without_the_store_lock() {
    let mut scratch = Scratch::new();
    let id = scratch.add("tick", "every 1 minute", Missed::Every);
    let store = scratch.store();
    let mut state = store.read().unwrap();
    let anchor = Timestamp::now().as_millisecond() - 150_000;
    state.schedules.get_mut(&id).unwrap().cursor_ms = anchor;
    store.write(&state).unwrap();
    let mut inner = TestCtx::new(&scratch.0.data_dir).with_setting("time_zone", "UTC");
    inner.stop_after_emits = Some(1);
    let mut ctx = LockProbeCtx {
        inner,
        lock: store.open_lock(".lock").unwrap(),
        got_lock: None,
    };
    assert_eq!(
        run(Request::Listen, &mut ctx).unwrap().result,
        ResultKind::Stopped
    );
    assert_eq!(ctx.got_lock, Some(true));
    assert_eq!(ctx.inner.emitted.len(), 1);
    let state = store.read().unwrap();
    let last = state.schedules[&id].schedule.last.unwrap();
    assert_eq!(last.due_ms, anchor + 60_000);
    assert!(last.passed);
}

#[test]
fn failed_filters_an_interrupted_tick() {
    let mut scratch = Scratch::new();
    let failed = scratch.add("failed", "every 1 minute", Missed::Skip);
    let passed = scratch.add("passed", "every 5 minutes", Missed::Skip);
    scratch.add("new", "every 10 minutes", Missed::Skip);
    let store = scratch.store();
    let mut state = store.read().unwrap();
    for (id, passed) in [(failed, false), (passed, true)] {
        let entry = state.schedules.get_mut(&id).unwrap();
        entry.schedule.last = Some(RunResult {
            due_ms: entry.cursor_ms,
            passed,
        });
    }
    store.write(&state).unwrap();
    let schedules = scratch.list(Request::Failed);
    assert_eq!(schedules.len(), 1);
    assert_eq!(schedules[0].id, failed);
}

#[cfg(target_os = "linux")]
#[test]
fn wakes_for_a_live_one_shot_and_stops_after_emitting() {
    let mut scratch = Scratch::new();
    let id = scratch.add("once", "once at 15:30 tomorrow", Missed::Every);
    let store = scratch.store();
    let mut state = store.read().unwrap();
    let due_ms = Timestamp::now().as_millisecond() + 100;
    state.schedules.get_mut(&id).unwrap().rule = schedule::Rule::Once { due_ms };
    store.write(&state).unwrap();
    scratch.0.stop_after_emits = Some(1);
    assert_eq!(
        scratch.call("listen", Request::Listen).unwrap().result,
        ResultKind::Stopped
    );
    assert_eq!(scratch.0.emitted[0].result, ResultKind::Tick { id, due_ms });
    assert!(Timestamp::now().as_millisecond() >= due_ms);
    scratch.0.stop_after_emits = Some(0);
    assert_eq!(
        scratch
            .call("listen-again", Request::Listen)
            .unwrap()
            .result,
        ResultKind::Stopped
    );
    assert_eq!(scratch.0.emitted.len(), 1);
    let state = store.read().unwrap();
    assert_eq!(state.schedules[&id].next(&TimeZone::UTC).unwrap(), None);
}

#[cfg(target_os = "linux")]
#[test]
fn idle_listener_reads_a_schedule_added_by_another_job() {
    let mut scratch = Scratch::new();
    let store = scratch.store();
    scratch.0.stop_after_emits = Some(1);
    let writer = std::thread::spawn(move || {
        let mut ctx = TestCtx::new(store.jobs.parent().unwrap()).with_setting("time_zone", "UTC");
        // Give the listener an empty snapshot so the change must wake it.
        std::thread::sleep(Duration::from_millis(100));
        let reply = run(
            Request::Add {
                schedule: "once at 15:30 tomorrow".into(),
                missed: Missed::Every,
            },
            &mut ctx,
        )
        .unwrap();
        let ResultKind::Added(schedule) = reply.result else {
            panic!("expected added schedule")
        };
        let lock = store.lock(&ctx).unwrap();
        let mut state = store.read().unwrap();
        let due_ms = Timestamp::now().as_millisecond() + 100;
        state.schedules.get_mut(&schedule.id).unwrap().rule = schedule::Rule::Once { due_ms };
        store.write(&state).unwrap();
        drop(lock);
        (schedule.id, due_ms)
    });
    assert_eq!(
        scratch.call("listen", Request::Listen).unwrap().result,
        ResultKind::Stopped
    );
    let (id, due_ms) = writer.join().unwrap();
    assert_eq!(scratch.0.emitted[0].result, ResultKind::Tick { id, due_ms });
}

#[test]
fn stops_while_waiting_for_the_store_lock() {
    let mut scratch = Scratch::new();
    let store = scratch.store();
    let lock = store.open_lock(".lock").unwrap();
    lock.lock().unwrap();
    scratch.0.stop_after_emits = Some(0);
    let start = Instant::now();
    assert!(matches!(
        scratch.call("list", Request::List),
        Err(Error::Stopped)
    ));
    assert!(start.elapsed() < Duration::from_secs(2));
    drop(lock);
}
