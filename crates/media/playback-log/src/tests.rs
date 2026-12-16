use super::*;
use au_core::TestCtx;
use serde_json::json;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "au-playback-log-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(TestCtx::new(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn call(&mut self, job: &str, request: Request) -> Result<Response, Error> {
        self.0.job_id = job.into();
        run(request, &mut self.0)
    }

    fn record(&mut self, file: &str, action: Action, position: u64, time: u64) -> u64 {
        let job = format!("{file}-{position}-{time}-{action:?}");
        let Response::Recorded { id } = self
            .call(&job, record(file, action, position, time))
            .unwrap()
        else {
            panic!("expected a record reply");
        };
        id
    }

    fn entries(&mut self) -> Vec<Entry> {
        let Response::History { entries } = self.call("fresh", Request::History).unwrap() else {
            panic!("expected history");
        };
        entries
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
}

fn record(file: &str, action: Action, position_ms: u64, time_ms: u64) -> Request {
    Request::Record(PlayerReport {
        file: file.into(),
        action,
        position_ms,
        time_ms,
        warnings: vec![],
    })
}

fn age(path: &Path, seconds: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(seconds))
        .unwrap();
}

fn timestamp(date: &str) -> u64 {
    DateTime::parse_from_rfc3339(date)
        .unwrap()
        .timestamp_millis() as u64
}

fn failed(jobs: &Path) -> Vec<(String, Vec<u8>)> {
    fs::read_dir(jobs)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".pending.failed-")
        })
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().into_owned(),
                fs::read(entry.path()).unwrap(),
            )
        })
        .collect()
}

fn can_read_private(folder: &Path) -> bool {
    let probe = folder.join(".probe");
    fs::write(&probe, "").unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o000)).unwrap();
    let readable = File::open(&probe).is_ok();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o600)).unwrap();
    fs::remove_file(&probe).unwrap();
    readable
}

#[test]
fn records_exact_reports_once_and_reads_fresh() {
    let mut scratch = Scratch::new();
    let event = record("movie", Action::Skipped { from_ms: 10 }, 400, 1234);
    let original = scratch.call("same", event).unwrap();
    assert_eq!(original, Response::Recorded { id: 1 });
    assert_eq!(
        scratch
            .call("same", record("other", Action::Played, 9, 7))
            .unwrap(),
        original
    );
    let Response::History { entries } = scratch.call("same", Request::History).unwrap() else {
        panic!("expected history instead of a cached reply");
    };
    assert_eq!(
        entries,
        vec![Entry {
            id: 1,
            report: PlayerReport {
                file: "movie".into(),
                action: Action::Skipped { from_ms: 10 },
                position_ms: 400,
                time_ms: 1234,
                warnings: vec![],
            }
        }]
    );
    scratch.record("film", Action::Stopped, 80, 1240);
    assert_eq!(scratch.entries().len(), 2);
    assert!(scratch.0.progress_calls >= 2);
}

#[test]
fn deletes_one_and_all_without_replaying_either_change() {
    let mut scratch = Scratch::new();
    let id = scratch.record("film", Action::Stopped, 23, 2);
    scratch.record("song", Action::Skipped { from_ms: 0 }, 1, 3);
    let one = Request::Delete { id: Some(id) };
    assert_eq!(
        scratch.call("one", one).unwrap(),
        Response::Deleted { count: 1 }
    );
    assert_eq!(
        scratch
            .call("one", Request::Delete { id: Some(id) })
            .unwrap(),
        Response::Deleted { count: 1 }
    );
    assert!(
        matches!(scratch.call("missing", Request::Delete { id: Some(id) }), Err(Error::NotFound(n)) if n == id)
    );
    let all = || Request::Delete { id: None };
    assert_eq!(
        scratch.call("all", all()).unwrap(),
        Response::Deleted { count: 1 }
    );
    assert!(scratch.entries().is_empty());
    let new_id = scratch.record("new", Action::Played, 0, 4);
    assert!(new_id > id);
    assert_eq!(
        scratch.call("all", all()).unwrap(),
        Response::Deleted { count: 1 }
    );
    assert_eq!(scratch.entries()[0].id, new_id);
}

#[test]
fn gives_only_latest_positive_stops_and_ranks_reported_skips() {
    let mut scratch = Scratch::new();
    scratch.record("open", Action::Stopped, 40, 10);
    scratch.record("open", Action::Played, 40, 30);
    scratch.record("film", Action::Stopped, 200, 31);
    scratch.record("film", Action::Stopped, 100, 29);
    scratch.record("zero", Action::Stopped, 0, 32);
    for (file, time) in [("b", 33), ("b", 34), ("a", 35), ("c", 36)] {
        scratch.record(file, Action::Skipped { from_ms: 4 }, 8, time);
    }
    assert_eq!(
        scratch.call("fresh", Request::Unfinished).unwrap(),
        Response::Unfinished {
            entries: vec![ResumePoint {
                file: "film".into(),
                position_ms: 200
            }],
        }
    );
    let Response::MostSkipped { files } = scratch.call("fresh", Request::MostSkipped).unwrap()
    else {
        panic!("expected most skipped");
    };
    let counts: Vec<_> = files
        .iter()
        .map(|file| (file.file.as_str(), file.count))
        .collect();
    assert_eq!(counts, vec![("b", 2), ("a", 1), ("c", 1)]);
    scratch.call("erase", Request::Delete { id: None }).unwrap();
    assert_eq!(
        scratch.call("fresh", Request::MostSkipped).unwrap(),
        Response::MostSkipped { files: vec![] }
    );
}

#[test]
fn stats_use_utc_dates_and_observed_positions() {
    let mut scratch = Scratch::new();
    let previous = timestamp("2024-01-03T13:00:00Z");
    let today = timestamp("2025-01-03T13:00:00Z");
    let old = scratch.record("past", Action::Played, 0, previous);
    scratch.record("film", Action::Played, 0, today);
    scratch.record("film", Action::Paused, 1000, today + 1000);
    scratch.record(
        "film",
        Action::Skipped { from_ms: 1000 },
        9000,
        today + 1500,
    );
    scratch.record("film", Action::Played, 9000, today + 2000);
    scratch.record(
        "film",
        Action::Skipped { from_ms: 10_000 },
        15_000,
        today + 3000,
    );
    scratch.record("film", Action::Stopped, 16_000, today + 4000);
    scratch.record("future", Action::Played, 0, today + 5000);

    let Response::Stats {
        most_played,
        hours_per_week,
        yearly_review,
        on_this_day,
    } = scratch
        .call(
            "fresh",
            Request::Stats {
                as_of_ms: Some(today + 4000),
            },
        )
        .unwrap()
    else {
        panic!("expected stats");
    };
    assert_eq!(
        most_played
            .iter()
            .map(|item| item.file.as_str())
            .collect::<Vec<_>>(),
        ["film", "past"]
    );
    assert_eq!(yearly_review.year, 2025);
    assert_eq!(yearly_review.plays, 1);
    assert_eq!(yearly_review.skips, 2);
    assert_eq!(yearly_review.played_ms, 3000);
    assert_eq!(
        hours_per_week,
        vec![Week {
            iso_year: 2025,
            iso_week: 1,
            played_ms: 3000
        }]
    );
    assert_eq!(
        on_this_day.iter().map(|entry| entry.id).collect::<Vec<_>>(),
        [old]
    );
    assert!(matches!(
        scratch.call("now", Request::Stats { as_of_ms: None }),
        Ok(Response::Stats { .. })
    ));
}

#[test]
fn removes_only_stale_temps_and_prunes_at_configured_age() {
    let mut scratch = Scratch::new();
    scratch.record("film", Action::Played, 1, 2);
    let data = scratch.0.data_dir.clone();
    let jobs = data.join("jobs");
    let receipt = fs::read_dir(&jobs)
        .unwrap()
        .filter_map(Result::ok)
        .find(|entry| entry.file_name().to_string_lossy().starts_with("job-"))
        .unwrap()
        .path();
    let stale = [
        data.join(".history.json.tmp-old"),
        jobs.join(".reply.tmp-old"),
    ];
    for path in &stale {
        fs::write(path, "partial").unwrap();
        age(path, 3601);
    }
    let fresh = data.join(".history.json.tmp-fresh");
    fs::write(&fresh, "fresh").unwrap();
    age(&receipt, 2 * 86_400);
    assert_eq!(scratch.entries().len(), 1);
    assert!(stale.iter().all(|path| !path.exists()));
    assert!(fresh.exists());
    assert!(receipt.exists());
    assert_eq!(
        scratch
            .0
            .logs
            .iter()
            .filter(|line| line.level == Level::Info && line.message.contains("old temp file"))
            .count(),
        2
    );
    scratch
        .0
        .settings
        .insert("job_memory_days".into(), "1".into());
    assert_eq!(scratch.entries().len(), 1);
    assert!(!receipt.exists());
}

#[test]
fn recovers_before_and_after_the_history_rename() {
    let mut scratch = Scratch::new();
    scratch.record("first", Action::Played, 0, 1);
    let data = scratch.0.data_dir.clone();
    for (id, published) in [(2, false), (3, true)] {
        let mut history: serde_json::Value =
            serde_json::from_slice(&fs::read(data.join("history.json")).unwrap()).unwrap();
        history["next_id"] = json!(id + 1);
        history["entries"].as_array_mut().unwrap().push(json!({
            "id": id, "report": { "file": "film", "action": "Played", "position_ms": 0, "time_ms": id }
        }));
        let temp = ".history.json.tmp-1-0";
        let snapshot = if published { "history.json" } else { temp };
        fs::write(data.join(snapshot), history.to_string()).unwrap();
        fs::write(
            data.join("jobs/.pending"),
            json!({
                "temp": temp, "job": "interrupted", "reply": {"Recorded": {"id": id}}
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            scratch
                .call("interrupted", record("film", Action::Played, 0, id))
                .unwrap(),
            Response::Recorded { id }
        );
        assert_eq!(scratch.entries().len() as u64, id);
        assert!(!data.join(temp).exists());
        assert!(!data.join("jobs/.pending").exists());
    }
}

#[test]
fn rejects_invalid_settings_and_input_and_honors_stop() {
    let mut scratch = Scratch::new();
    for bad in ["", "-1", "18446744073709551615"] {
        scratch
            .0
            .settings
            .insert("job_memory_days".into(), bad.into());
        assert!(
            matches!(scratch.call("get", Request::History), Err(Error::InvalidSetting(value)) if value == bad)
        );
    }
    scratch.0.settings.clear();
    assert!(matches!(
        scratch.call("bad", record("", Action::Played, 0, 0)),
        Err(Error::InvalidFile)
    ));
    assert!(matches!(
        scratch.call("bad", record("film", Action::Played, 0, u64::MAX)),
        Err(Error::InvalidTime(u64::MAX))
    ));
    assert!(matches!(
        scratch.call(
            "bad",
            Request::Stats {
                as_of_ms: Some(u64::MAX)
            }
        ),
        Err(Error::InvalidTime(u64::MAX))
    ));
    scratch.0.stop_after_emits = Some(0);
    assert!(matches!(
        scratch.call("halted", record("film", Action::Played, 0, 0)),
        Err(Error::Stopping)
    ));
    assert!(!scratch.0.data_dir.join("history.json").exists());
}

#[test]
fn reports_io_and_corrupt_store_errors() {
    let mut scratch = Scratch::new();
    let data = scratch.0.data_dir.clone();
    fs::write(data.join("jobs"), "").unwrap();
    assert!(matches!(
        scratch.call("get", Request::History),
        Err(Error::Io(_))
    ));
    fs::remove_file(data.join("jobs")).unwrap();
    fs::write(data.join("history.json"), "{").unwrap();
    assert!(matches!(
        scratch.call("get", Request::History),
        Err(Error::Data(_))
    ));
}

#[test]
fn quarantines_a_damaged_journal_and_carries_on() {
    let mut scratch = Scratch::new();
    let jobs = scratch.0.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let first = b"not a pending record";
    fs::write(jobs.join(".pending"), first).unwrap();
    assert_eq!(scratch.record("film", Action::Played, 1, 2), 1);
    let quarantined = failed(&jobs);
    assert_eq!(quarantined.len(), 1);
    assert_eq!(quarantined[0].1, first.to_vec());
    assert!(!jobs.join(".pending").exists());
    assert!(scratch.0.logs.iter().any(|line| line.level == Level::Red));

    fs::write(jobs.join(".pending"), b"another bad record").unwrap();
    scratch.record("song", Action::Played, 1, 3);
    let quarantined = failed(&jobs);
    assert_eq!(quarantined.len(), 2);
    assert_ne!(quarantined[0].0, quarantined[1].0);
}

#[test]
fn keeps_the_journal_on_a_transient_error() {
    let mut scratch = Scratch::new();
    let jobs = scratch.0.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    if can_read_private(&jobs) {
        return;
    }
    let pending = jobs.join(".pending");
    fs::write(&pending, "kept").unwrap();
    fs::set_permissions(&pending, fs::Permissions::from_mode(0o000)).unwrap();
    let result = scratch.call("get", Request::History);
    fs::set_permissions(&pending, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(result, Err(Error::Io(_))));
    assert_eq!(fs::read(&pending).unwrap(), b"kept");
    assert!(failed(&jobs).is_empty());
}

#[test]
fn stops_while_waiting_for_the_store_lock() {
    let mut scratch = Scratch::new();
    let jobs = scratch.0.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let held = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(jobs.join(".lock"))
        .unwrap();
    held.lock().unwrap();
    scratch.0.stop_after_emits = Some(0);
    let start = std::time::Instant::now();
    assert!(matches!(
        scratch.call("get", Request::History),
        Err(Error::Stopping)
    ));
    assert!(start.elapsed() < Duration::from_secs(2));
    held.unlock().unwrap();
}

#[test]
fn cleanup_keeps_a_temp_named_by_a_failed_journal() {
    let mut scratch = Scratch::new();
    let data = scratch.0.data_dir.clone();
    let jobs = data.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let named = data.join(".history.json.tmp-1-0");
    let other = data.join(".history.json.tmp-9-9");
    for path in [&named, &other] {
        fs::write(path, "staged").unwrap();
        age(path, 3_601);
    }
    fs::write(
        jobs.join(".pending"),
        r#"{"temp":".history.json.tmp-1-0","job":"interrupted","reply":{"Unknown":{}}}"#,
    )
    .unwrap();
    scratch.record("film", Action::Played, 1, 2);
    assert!(named.exists());
    assert!(!other.exists());
    assert!(scratch.0.logs.iter().any(|line| line.level == Level::Red));
}
