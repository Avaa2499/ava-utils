use super::*;
use au_core::TestCtx;
use std::fs::File;
use tempfile::TempDir;

pub(super) struct Scratch {
    root: TempDir,
    pub ctx: TestCtx<Response>,
    pub destination: PathBuf,
    pub trash: PathBuf,
}

impl Scratch {
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let trash = root.path().join("trash");
        let destination = root.path().join("destination");
        fs::create_dir(&destination).unwrap();
        let ctx = TestCtx::new(root.path().join("data"))
            .with_setting("trash_folder", trash.to_str().unwrap());
        Self {
            root,
            ctx,
            destination,
            trash,
        }
    }

    pub fn file(&self, name: &str, contents: &[u8]) -> PathBuf {
        let path = self.root.path().join(name);
        fs::write(&path, contents).unwrap();
        path
    }

    fn copy(&self, files: Vec<PathBuf>, conflict: Conflict) -> Request {
        Request::Copy {
            files,
            destination: self.destination.clone(),
            conflict,
        }
    }

    fn move_files(&self, files: Vec<PathBuf>) -> Request {
        Request::Move {
            files,
            destination: self.destination.clone(),
            conflict: Conflict::Skip,
        }
    }
}

#[test]
fn copies_and_replays_without_touching_files() {
    let mut scratch = Scratch::new();
    let contents = vec![42; 384 * 1024];
    let source = scratch.file("file", &contents);
    let request = || Request::Copy {
        files: vec![source.clone()],
        destination: scratch.destination.clone(),
        conflict: Conflict::KeepBoth,
    };
    let reply = run(request(), &mut scratch.ctx).unwrap();
    assert_eq!(reply.operations[0].action, Action::Copy);
    assert_eq!(reply.operations[0].bytes, contents.len() as u64);
    assert_eq!(
        fs::read(scratch.destination.join("file")).unwrap(),
        contents
    );
    assert!(scratch.ctx.progress_calls >= 6);
    fs::write(&source, "changed").unwrap();
    assert_eq!(run(request(), &mut scratch.ctx).unwrap(), reply);
    assert!(!scratch.destination.join("file.1").exists());
}

#[test]
fn move_keeps_original_on_collision_and_reports_missing_files() {
    let mut scratch = Scratch::new();
    let source = scratch.file("file", b"original");
    let target = scratch.destination.join("file");
    fs::write(&target, b"existing").unwrap();
    let missing = source.with_file_name("missing");
    let request = || Request::Move {
        files: vec![missing.clone(), source.clone()],
        destination: scratch.destination.clone(),
        conflict: Conflict::Skip,
    };
    let error = run(request(), &mut scratch.ctx).unwrap_err();
    let Error::AllSkipped(skipped) = &error else {
        panic!("expected all files skipped, got {error}");
    };
    assert_eq!(skipped.len(), 2);
    assert_eq!(skipped[0].path, missing);
    assert!(skipped[0].reason.contains("No such file or directory"));
    assert_eq!(skipped[1].path, source);
    assert_eq!(skipped[1].reason, "destination already exists");
    assert!(
        scratch
            .ctx
            .logs
            .iter()
            .all(|line| line.level == Level::Yellow)
    );
    assert_eq!(fs::read(&target).unwrap(), b"existing");
    assert_eq!(fs::read(&source).unwrap(), b"original");

    // The same ID still returns the original error after both skips are resolved.
    fs::write(&missing, b"new").unwrap();
    fs::remove_file(&target).unwrap();
    assert_eq!(
        run(request(), &mut scratch.ctx).unwrap_err().to_string(),
        error.to_string()
    );
    assert_eq!(fs::read(missing).unwrap(), b"new");
    assert!(!target.exists());
    fs::write(&target, b"existing").unwrap();

    scratch.ctx.job_id = "move-new".into();
    let request = || Request::Move {
        files: vec![source.clone()],
        destination: scratch.destination.clone(),
        conflict: Conflict::KeepBoth,
    };
    let reply = run(request(), &mut scratch.ctx).unwrap();
    assert_eq!(reply.operations[0].action, Action::Move);
    assert!(!source.exists());
    assert_eq!(
        fs::read(scratch.destination.join("file.1")).unwrap(),
        b"original"
    );
    fs::write(&source, b"replacement").unwrap();
    assert_eq!(run(request(), &mut scratch.ctx).unwrap(), reply);
    assert_eq!(fs::read(source).unwrap(), b"replacement");
}

#[test]
fn trash_writes_metadata_and_move_restores() {
    let mut scratch = Scratch::new();
    let source = scratch.file("a % file", b"original");
    let request = || Request::Trash {
        files: vec![source.clone()],
    };
    let reply = run(request(), &mut scratch.ctx).unwrap();
    let trashed = scratch.trash.join("files/a % file");
    let info = scratch.trash.join("info/a % file.trashinfo");
    assert_eq!(reply.operations[0].destination.as_ref(), Some(&trashed));
    assert!(!source.exists());
    let metadata = fs::read_to_string(&info).unwrap();
    assert!(metadata.starts_with("[Trash Info]\nPath=/"));
    assert!(metadata.contains("/a%20%25%20file\nDeletionDate="));
    assert_eq!(run(request(), &mut scratch.ctx).unwrap(), reply);

    scratch.ctx.job_id = "restore".into();
    let request = Request::Move {
        files: vec![trashed.clone()],
        destination: scratch.root.path().to_path_buf(),
        conflict: Conflict::Skip,
    };
    assert_eq!(run(request, &mut scratch.ctx).unwrap().operations.len(), 1);
    assert!(!trashed.exists());
    assert!(!info.exists());
    assert_eq!(fs::read(source).unwrap(), b"original");
}

#[test]
fn permanent_delete_requires_confirmation_and_trash() {
    let mut scratch = Scratch::new();
    let source = scratch.file("file", b"original");
    let request = |confirmed| Request::Delete {
        files: vec![source.clone()],
        confirmed,
    };
    assert!(matches!(
        run(request(false), &mut scratch.ctx),
        Err(Error::ConfirmationRequired)
    ));
    assert!(matches!(
        run(request(true), &mut scratch.ctx),
        Err(Error::AllSkipped(skipped)) if skipped.len() == 1
            && skipped[0].path == source
            && skipped[0].reason.contains("requires a file in the configured trash")
    ));
    assert!(source.exists());

    scratch.ctx.job_id = "trash".into();
    let reply = run(
        Request::Trash {
            files: vec![source],
        },
        &mut scratch.ctx,
    )
    .unwrap();
    let trashed = reply.operations[0].destination.clone().unwrap();
    let info = scratch.trash.join("info/file.trashinfo");
    let metadata = fs::read(&info).unwrap();
    scratch.ctx.job_id = "delete".into();
    let request = || Request::Delete {
        files: vec![trashed.clone()],
        confirmed: true,
    };
    let reply = run(request(), &mut scratch.ctx).unwrap();
    assert_eq!(reply.operations[0].action, Action::Delete);
    assert!(!trashed.exists());
    assert!(!info.exists());
    fs::write(&trashed, "replacement").unwrap();
    fs::write(&info, metadata).unwrap();
    assert_eq!(run(request(), &mut scratch.ctx).unwrap(), reply);
    assert_eq!(fs::read_to_string(trashed).unwrap(), "replacement");
    assert!(info.exists());
}

#[test]
fn validates_settings_and_request() {
    let mut scratch = Scratch::new();
    for (setting, value) in [
        ("job_memory_days", "-1"),
        ("job_memory_days", "18446744073709551615"),
        ("trash_folder", "relative"),
        ("trash_folder", "/bad\0path"),
    ] {
        scratch.ctx.settings.insert(setting.into(), value.into());
        assert!(matches!(
            run(Request::Trash { files: vec![] }, &mut scratch.ctx),
            Err(Error::InvalidSetting(name, _)) if name == setting
        ));
        scratch.ctx.settings.remove(setting);
        scratch
            .ctx
            .settings
            .insert("trash_folder".into(), scratch.trash.display().to_string());
    }
    assert!(matches!(
        run(Request::Trash { files: vec![] }, &mut scratch.ctx),
        Err(Error::EmptyFiles)
    ));
}

#[test]
fn prunes_expired_replies_and_old_temps_but_keeps_audit() {
    let mut scratch = Scratch::new();
    let source = scratch.file("file", b"original");
    let request = scratch.copy(vec![source.clone()], Conflict::KeepBoth);
    run(request, &mut scratch.ctx).unwrap();
    let jobs = scratch.ctx.data_dir.join("jobs");
    let records = scratch.ctx.data_dir.join("records");
    let key = blake3::hash(scratch.ctx.job_id.as_bytes()).to_hex();
    let old = scratch.ctx.data_dir.join(".old.tmp-1");
    let fresh = jobs.join(".new.tmp-2");
    let old_time = SystemTime::now() - Duration::from_secs(2 * 86_400);
    File::create(&old).unwrap().set_modified(old_time).unwrap();
    File::create(&fresh).unwrap();
    File::open(jobs.join(key.as_str()))
        .unwrap()
        .set_modified(old_time)
        .unwrap();
    scratch
        .ctx
        .settings
        .insert("job_memory_days".into(), "1".into());

    let request = scratch.copy(vec![source], Conflict::KeepBoth);
    run(request, &mut scratch.ctx).unwrap();
    assert!(scratch.destination.join("file.1").exists());
    assert!(!old.exists());
    assert!(fresh.exists());
    assert_eq!(fs::read_dir(records).unwrap().count(), 2);
    assert_eq!(
        scratch
            .ctx
            .logs
            .iter()
            .filter(|line| line.message.contains("Removed old temp file"))
            .count(),
        1
    );
}

#[test]
fn refuses_reused_ids_for_different_requests_and_reports_bad_records() {
    let mut scratch = Scratch::new();
    let source = scratch.file("file", b"original");
    let request = scratch.copy(vec![source.clone()], Conflict::Skip);
    run(request, &mut scratch.ctx).unwrap();
    let request = scratch.move_files(vec![source.clone()]);
    assert!(matches!(
        run(request, &mut scratch.ctx),
        Err(Error::JobMismatch)
    ));
    let key = blake3::hash(scratch.ctx.job_id.as_bytes()).to_hex();
    fs::write(
        scratch.ctx.data_dir.join("jobs").join(key.as_str()),
        b"broken",
    )
    .unwrap();
    let request = scratch.copy(vec![source], Conflict::Skip);
    assert!(matches!(
        run(request, &mut scratch.ctx),
        Err(Error::Record(_))
    ));
}

#[test]
fn reports_io_errors_and_refuses_links_and_directories() {
    let mut scratch = Scratch::new();
    let source = scratch.file("file", b"original");
    let link = scratch.root.path().join("link");
    std::os::unix::fs::symlink(&source, &link).unwrap();
    let request = scratch.move_files(vec![link, scratch.destination.clone()]);
    assert!(matches!(
        run(request, &mut scratch.ctx),
        Err(Error::AllSkipped(skipped)) if skipped.len() == 2
    ));
    let jobs = scratch.ctx.data_dir.join("jobs");
    fs::remove_dir_all(&jobs).unwrap();
    fs::write(jobs, b"occupied").unwrap();
    let request = scratch.move_files(vec![source]);
    assert!(matches!(run(request, &mut scratch.ctx), Err(Error::Io(_))));
}

#[test]
fn trash_fails_when_every_file_is_skipped_and_succeeds_with_a_partial_result() {
    let mut scratch = Scratch::new();
    let source = scratch.file("file", b"original");
    let missing = source.with_file_name("missing");
    let request = |files| Request::Trash { files };
    assert!(matches!(
        run(request(vec![missing.clone()]), &mut scratch.ctx),
        Err(Error::AllSkipped(skipped)) if skipped.len() == 1 && skipped[0].path == missing
    ));

    scratch.ctx.job_id = "trash-mixed".into();
    let mixed = || request(vec![missing.clone(), source.clone()]);
    let reply = run(mixed(), &mut scratch.ctx).unwrap();
    assert_eq!(reply.operations.len(), 1);
    assert_eq!(reply.operations[0].action, Action::Trash);
    assert_eq!(reply.skipped.len(), 1);
    assert_eq!(reply.skipped[0].path, missing);
    assert_eq!(run(mixed(), &mut scratch.ctx).unwrap(), reply);
}

#[test]
fn stops_when_the_job_lock_is_held() {
    let mut scratch = Scratch::new();
    let source = scratch.file("file", b"original");
    let jobs = scratch.ctx.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let held = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(jobs.join(".lock"))
        .unwrap();
    held.lock().unwrap();
    scratch.ctx.stop_after_emits = Some(0);
    let start = std::time::Instant::now();
    assert!(matches!(
        run(scratch.move_files(vec![source.clone()]), &mut scratch.ctx),
        Err(Error::Stopped)
    ));
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(source.exists());
    drop(held);
}

#[test]
fn stops_without_changing_the_selected_file() {
    let mut scratch = Scratch::new();
    let source = scratch.file("file", b"original");
    scratch.ctx.stop_after_emits = Some(0);
    let request = scratch.move_files(vec![source.clone()]);
    let reply = run(request, &mut scratch.ctx).unwrap();
    assert!(reply.stopped);
    assert!(reply.operations.is_empty());
    assert!(source.exists());
    scratch.ctx.stop_after_emits = None;
    let request = scratch.move_files(vec![source]);
    assert_eq!(run(request, &mut scratch.ctx).unwrap(), reply);
}
