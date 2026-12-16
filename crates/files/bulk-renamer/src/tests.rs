use super::*;
use au_core::TestCtx;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

struct Scratch {
    root: PathBuf,
    ctx: TestCtx<Response>,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "bulk-renamer-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&root).unwrap();
        let ctx = TestCtx::new(root.join("data"));
        Self { root, ctx }
    }

    fn put(&self, name: &str, text: &str) -> PathBuf {
        let path = self.root.join(name);
        fs::write(&path, text).unwrap();
        path
    }

    fn name(&self, from: &str, to: &str) -> Name {
        Name {
            file: self.root.join(from),
            new_name: to.into(),
        }
    }

    fn call(&mut self, id: &str, request: Request) -> Result<Response, Error> {
        self.ctx.job_id = id.into();
        run(request, &mut self.ctx)
    }

    fn apply(&mut self, id: &str, pairs: &[(&str, &str)]) -> Result<Response, Error> {
        let names = pairs.iter().map(|(from, to)| self.name(from, to)).collect();
        self.call(id, Request::Apply { names })
    }

    fn undo(&mut self, id: &str, batch: &str) -> Result<Response, Error> {
        self.call(
            id,
            Request::Undo {
                batch_id: batch.into(),
            },
        )
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn previews_patterns_fresh_even_with_a_completed_job_id() {
    let mut test = Scratch::new();
    let a = test.put("a.jpg", "a");
    let b = test.put("b.jpg", "b");
    let preview = || Request::Preview {
        input: Input::Pattern {
            files: vec![a.clone(), b.clone()],
            pattern: "{n}-{stem}.{ext}".into(),
        },
    };
    let first = test.call("id", preview()).unwrap();
    assert_eq!(first.batch_id, None);
    assert_eq!(
        first.changes,
        vec![
            Change {
                from: a.clone(),
                to: test.root.join("1-a.jpg")
            },
            Change {
                from: b.clone(),
                to: test.root.join("2-b.jpg")
            },
        ]
    );
    assert!(!first.changes[0].to.exists());
    assert!(test.ctx.progress_calls >= 2);

    test.apply("id", &[("a.jpg", "new.jpg")]).unwrap();
    assert!(
        matches!(test.call("id", preview()), Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound)
    );
}

#[test]
fn previews_explicit_names_then_applies_and_undoes_a_swap() {
    let mut test = Scratch::new();
    let a = test.put("a", "one");
    let b = test.put("b", "two");
    let names = vec![test.name("a", "b"), test.name("b", "a")];
    let preview = test
        .call(
            "review",
            Request::Preview {
                input: Input::Names(names.clone()),
            },
        )
        .unwrap();
    assert_eq!(fs::read_to_string(&a).unwrap(), "one");
    let applied = test
        .call(
            "apply",
            Request::Apply {
                names: names.clone(),
            },
        )
        .unwrap();
    assert_eq!(applied.changes, preview.changes);
    assert_eq!(fs::read_to_string(&a).unwrap(), "two");
    assert_eq!(fs::read_to_string(&b).unwrap(), "one");
    assert_eq!(
        test.call("apply", Request::Apply { names }).unwrap(),
        applied
    );
    assert_eq!(fs::read_to_string(&a).unwrap(), "two");

    let undone = test.undo("undo", "apply").unwrap();
    assert_eq!(
        undone.changes[0],
        Change {
            from: b.clone(),
            to: a.clone()
        }
    );
    assert_eq!(fs::read_to_string(&a).unwrap(), "one");
    assert_eq!(fs::read_to_string(&b).unwrap(), "two");
    assert_eq!(test.undo("undo", "apply").unwrap(), undone);
    assert!(matches!(
        test.undo("again", "apply"),
        Err(Error::UnknownBatch(_))
    ));
}

#[test]
fn refuses_the_whole_batch_on_duplicates_and_occupied_targets() {
    let mut test = Scratch::new();
    let a = test.put("a", "one");
    let b = test.put("b", "two");
    let c = test.put("c", "three");
    for pairs in [
        [("a", "x"), ("b", "x")],
        [("a", "x"), ("a", "y")],
        [("a", "x"), ("b", "c")],
    ] {
        assert!(matches!(
            test.apply("apply", &pairs),
            Err(Error::Conflict(_))
        ));
    }
    assert_eq!(fs::read_to_string(a).unwrap(), "one");
    assert_eq!(fs::read_to_string(b).unwrap(), "two");
    assert_eq!(fs::read_to_string(c).unwrap(), "three");
    assert!(!test.root.join("x").exists());
}

#[test]
fn refuses_dangling_links_and_undo_with_an_occupied_original() {
    let mut test = Scratch::new();
    test.put("a", "one");
    std::os::unix::fs::symlink("missing", test.root.join("link")).unwrap();
    assert!(matches!(
        test.apply("apply", &[("a", "link")]),
        Err(Error::Conflict(_))
    ));
    test.apply("apply", &[("a", "b")]).unwrap();
    let a = test.put("a", "replacement");
    assert!(matches!(
        test.undo("undo", "apply"),
        Err(Error::Conflict(_))
    ));
    assert_eq!(fs::read_to_string(a).unwrap(), "replacement");
    assert_eq!(fs::read_to_string(test.root.join("b")).unwrap(), "one");
}

#[test]
fn rejects_bad_inputs_and_settings() {
    let mut test = Scratch::new();
    let file = test.put("a", "one");
    assert!(matches!(test.apply("a", &[]), Err(Error::InvalidBatch)));
    for id in [String::new(), "x".repeat(101)] {
        assert!(matches!(
            test.apply(&id, &[("a", "b")]),
            Err(Error::InvalidJobId)
        ));
    }
    for name in ["", ".", "..", "../b", "a/b", "a\0b"] {
        assert!(matches!(
            test.apply("a", &[("a", name)]),
            Err(Error::InvalidName(_))
        ));
    }
    for pattern in ["{unknown}", "{name", "a}", "}{name}"] {
        assert!(matches!(
            test.call(
                "preview",
                Request::Preview {
                    input: Input::Pattern {
                        files: vec![file.clone()],
                        pattern: pattern.into()
                    },
                }
            ),
            Err(Error::InvalidPattern(_))
        ));
    }
    assert!(matches!(
        test.undo("u", "missing"),
        Err(Error::UnknownBatch(_))
    ));
    test.ctx
        .settings
        .insert("job_memory_days".into(), "-1".into());
    assert!(matches!(
        test.apply("a", &[("a", "b")]),
        Err(Error::InvalidSetting(_))
    ));
}

fn age(path: &Path, seconds: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(seconds))
        .unwrap();
}

#[test]
fn prunes_expired_replies_but_keeps_undo_and_logs_old_temp_cleanup() {
    let mut test = Scratch::new();
    test.put("a", "one");
    test.apply("apply", &[("a", "b")]).unwrap();
    let jobs = test.ctx.data_dir.join("jobs");
    let reply = jobs.join(jobs::key("apply"));
    let old = jobs.join(".pending.tmp-old");
    let young = jobs.join(".pending.tmp-new");
    fs::write(&old, "").unwrap();
    fs::write(&young, "").unwrap();
    age(&old, 3601);
    age(&reply, 172_800);
    test.ctx
        .settings
        .insert("job_memory_days".into(), "1".into());
    test.undo("undo", "apply").unwrap();
    assert!(!old.exists());
    assert!(!reply.exists());
    assert!(young.exists());
    assert!(test.root.join("a").exists());
    assert_eq!(
        test.ctx
            .logs
            .iter()
            .filter(
                |line| line.level == Level::Info && line.message.contains("Removed old temp file")
            )
            .count(),
        1
    );
}

#[test]
fn stops_when_the_job_lock_is_held() {
    let mut test = Scratch::new();
    let file = test.put("a", "one");
    let jobs = test.ctx.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let held = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(jobs.join(".lock"))
        .unwrap();
    held.lock().unwrap();
    test.ctx.stop_after_emits = Some(0);
    let start = std::time::Instant::now();
    assert!(matches!(
        test.apply("apply", &[("a", "b")]),
        Err(Error::Stopped)
    ));
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(file.exists());
    drop(held);
}

#[test]
fn stops_without_moving_files_and_reports_corrupt_records() {
    let mut test = Scratch::new();
    let file = test.put("a", "one");
    test.ctx.stop_after_emits = Some(0);
    assert!(matches!(
        test.apply("apply", &[("a", "b")]),
        Err(Error::Stopped)
    ));
    assert!(file.exists());

    test.ctx.stop_after_emits = None;
    fs::write(test.ctx.data_dir.join("jobs/pending"), "bad json").unwrap();
    assert!(matches!(
        test.apply("apply", &[("a", "b")]),
        Err(Error::Record(_))
    ));
}

#[test]
fn rolls_back_publication_if_the_destination_appears_after_preflight() {
    recovery_case(true);
}

#[test]
fn resumes_after_publishing_one_move_and_replays_the_reply() {
    recovery_case(false);
}

fn recovery_case(conflict: bool) {
    let mut test = Scratch::new();
    let a = test.put("a", "one");
    let b = test.put("b", "two");
    let jobs = test.ctx.data_dir.join("jobs");
    fs::create_dir(&jobs).unwrap();
    let staged = test.root.join(".bulk-renamer.tmp-recovery");
    let x = test.root.join("x");
    let y = test.root.join("y");
    let a_identity = identity(&a).unwrap().unwrap();
    let b_identity = identity(&b).unwrap().unwrap();
    fs::rename(&a, &x).unwrap();
    fs::rename(&b, &staged).unwrap();
    if conflict {
        fs::write(&y, "external").unwrap();
    }
    fs::write(jobs.join("pending"), serde_json::to_vec(&serde_json::json!({
        "id": "apply",
        "undo": null,
        "phase": "Publish",
        "moves": [
            { "change": { "from": a, "to": x }, "identity": a_identity, "staged": test.root.join(".bulk-renamer.tmp-first") },
            { "change": { "from": b, "to": y }, "identity": b_identity, "staged": staged },
        ]
    })).unwrap()).unwrap();

    let result = test.apply("apply", &[("a", "x"), ("b", "y")]);
    if conflict {
        assert!(matches!(result, Err(Error::Conflict(path)) if path == y));
        assert_eq!(fs::read_to_string(a).unwrap(), "one");
        assert_eq!(fs::read_to_string(b).unwrap(), "two");
        assert_eq!(fs::read_to_string(y).unwrap(), "external");
        assert!(!x.exists());
    } else {
        assert_eq!(result.unwrap().batch_id.as_deref(), Some("apply"));
        assert_eq!(fs::read_to_string(x).unwrap(), "one");
        assert_eq!(fs::read_to_string(y).unwrap(), "two");
    }
    assert!(!staged.exists());
    assert!(!jobs.join("pending").exists());
}
