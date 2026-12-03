use super::*;
use au_core::TestCtx;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread;

struct Scratch {
    root: PathBuf,
    ctx: TestCtx<Response>,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("au-watch-{}-{id}", std::process::id()));
            match fs::create_dir(&root) {
                Ok(()) => {
                    let ctx = TestCtx::new(root.join("install/file-watcher"));
                    return Self { root, ctx };
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn watch(&mut self, folders: Vec<PathBuf>) -> Result<Response, Error> {
        run(Request::Watch { folders }, &mut self.ctx)
    }

    fn setting(&mut self, key: &str, value: &str) {
        self.ctx.settings.insert(key.into(), value.into());
    }

    // Repeat the trigger until the listener receives it. Removing the watched
    // root on timeout releases the listener even if an expected event is absent.
    fn listen(
        &mut self,
        folder: PathBuf,
        timeout: Duration,
        interval: Duration,
        mut trigger: impl FnMut() + Send,
    ) -> Response {
        self.ctx.stop_after_emits = Some(1);
        thread::scope(|scope| {
            let (done, wait) = channel();
            let root = folder.clone();
            let worker = scope.spawn(move || {
                let start = std::time::Instant::now();
                loop {
                    match wait.recv_timeout(interval) {
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => return false,
                        Err(RecvTimeoutError::Timeout) if start.elapsed() >= timeout => {
                            fs::remove_dir_all(root).unwrap();
                            return true;
                        }
                        Err(RecvTimeoutError::Timeout) => trigger(),
                    }
                }
            });
            let result = self.watch(vec![folder]);
            let _ = done.send(());
            assert!(!worker.join().unwrap(), "listener timed out");
            result.unwrap()
        })
    }

    fn changes(&self) -> &[Change] {
        let [Response::Changes { changes }] = self.ctx.emitted.as_slice() else {
            panic!("expected exactly one change batch");
        };
        changes
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn groups_added_changed_and_removed_paths() {
    let mut scratch = Scratch::new();
    let folder = scratch.root.join("watched");
    let nested = folder.join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("existing"), "old").unwrap();
    fs::write(nested.join("remove"), "").unwrap();
    fs::write(nested.join("untouched"), "").unwrap();
    scratch.setting("quiet_ms", "30");
    let mut sequence = 0;
    assert_eq!(
        scratch.listen(
            folder,
            Duration::from_secs(4),
            Duration::from_millis(100),
            || {
                fs::write(nested.join(format!("added-{sequence}")), "new").unwrap();
                fs::write(nested.join("existing"), "changed").unwrap();
                let renamed = nested.join(format!("renamed-{sequence}"));
                fs::rename(nested.join("remove"), &renamed).unwrap();
                fs::rename(renamed, nested.join("remove")).unwrap();
                fs::write(nested.join(format!("delete-{sequence}")), "").unwrap();
                fs::remove_file(nested.join(format!("delete-{sequence}"))).unwrap();
                sequence += 1;
            }
        ),
        Response::Stopped { skipped: vec![] }
    );
    let changes = scratch.changes();
    assert!(
        changes
            .iter()
            .any(|change| change.kind == ChangeKind::Added)
    );
    assert!(changes.contains(&Change {
        path: nested.join("existing").canonicalize().unwrap(),
        kind: ChangeKind::Changed,
    }));
    assert!(
        changes
            .iter()
            .any(|change| change.kind == ChangeKind::Removed)
    );
    assert!(
        !changes
            .iter()
            .any(|change| change.path.ends_with("untouched"))
    );
    assert!(scratch.ctx.progress_calls >= changes.len());
    assert!(
        scratch
            .ctx
            .logs
            .iter()
            .any(|line| line.level == Level::Info)
    );
}

#[test]
fn sends_a_burst_at_the_maximum_delay() {
    let mut scratch = Scratch::new();
    let folder = scratch.root.join("watched");
    fs::create_dir(&folder).unwrap();
    scratch.setting("quiet_ms", "60000");
    scratch.setting("max_delay_ms", "100");
    scratch.listen(
        folder.clone(),
        Duration::from_secs(4),
        Duration::from_millis(10),
        || {
            fs::write(folder.join("busy"), "event").unwrap();
        },
    );
    assert!(!scratch.changes().is_empty());
}

#[test]
fn excludes_the_install_tree_when_watching_its_parent() {
    let mut scratch = Scratch::new();
    // Keep the watched parent separate from Scratch so timeout cleanup is safe.
    let parent = scratch.root.join("parent");
    fs::create_dir(&parent).unwrap();
    let private = parent.join("private");
    fs::create_dir(&private).unwrap();
    scratch.setting("install_dir", private.to_str().unwrap());
    scratch.setting("quiet_ms", "20");
    scratch.listen(
        parent.clone(),
        Duration::from_secs(4),
        Duration::from_millis(75),
        || {
            fs::write(private.join("secret"), "ignored").unwrap();
            fs::write(parent.join("visible"), "reported").unwrap();
        },
    );
    assert_eq!(scratch.changes().len(), 1);
    assert!(scratch.changes()[0].path.ends_with("visible"));
}

#[test]
fn follows_directories_moved_into_a_watched_folder() {
    let mut scratch = Scratch::new();
    let folder = scratch.root.join("watched");
    let source = scratch.root.join("source");
    let destination = folder.join("incoming");
    fs::create_dir(&folder).unwrap();
    fs::create_dir_all(source.join("nested")).unwrap();
    fs::write(source.join("nested/untouched"), "").unwrap();

    scratch.setting("quiet_ms", "200");
    scratch.setting("max_delay_ms", "500");
    scratch.listen(
        folder,
        Duration::from_secs(4),
        Duration::from_millis(50),
        || {
            if source.exists() {
                fs::rename(&source, &destination).unwrap();
            }
            fs::write(destination.join("nested/edited"), "edit").unwrap();
        },
    );
    assert!(
        scratch
            .changes()
            .iter()
            .any(|change| change.path.ends_with("nested/edited"))
    );
    assert!(
        !scratch
            .changes()
            .iter()
            .any(|change| change.path.ends_with("untouched"))
    );
}

#[test]
fn rejects_empty_requests_and_bad_settings() {
    let mut scratch = Scratch::new();
    assert!(matches!(scratch.watch(vec![]), Err(Error::NoFolders)));
    for setting in ["quiet_ms", "max_delay_ms", "install_dir"] {
        scratch.setting(setting, "\0");
        assert!(matches!(
            scratch.watch(vec![scratch.root.clone()]),
            Err(Error::InvalidSetting { name, .. }) if name == setting
        ));
        scratch.ctx.settings.clear();
    }
}

#[test]
fn reports_unreadable_and_excluded_roots() {
    let mut scratch = Scratch::new();
    let excluded = scratch.root.join("install");
    let alias = scratch.root.join("alias");
    std::os::unix::fs::symlink(&excluded, &alias).unwrap();
    let Response::Stopped { skipped } = scratch
        .watch(vec![scratch.root.join("missing"), alias])
        .unwrap()
    else {
        panic!("expected stopped response");
    };
    assert_eq!(skipped.len(), 2);
    assert_eq!(
        scratch
            .ctx
            .logs
            .iter()
            .filter(|line| line.level == Level::Yellow)
            .count(),
        2
    );
    assert!(scratch.ctx.emitted.is_empty());
}

#[test]
fn removes_only_old_temp_files_from_its_data_folder() {
    let mut scratch = Scratch::new();
    let data = &scratch.ctx.data_dir;
    let old = data.join(".result.tmp-old");
    let young = data.join(".result.tmp-young");
    let outside = scratch.root.join(".result.tmp-outside");
    for path in [&old, &outside] {
        let file = fs::File::create(path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(3601))
            .unwrap();
    }
    fs::write(&young, "").unwrap();
    scratch.ctx.stop_after_emits = Some(0);
    assert_eq!(
        scratch.watch(vec![scratch.root.clone()]).unwrap(),
        Response::Stopped { skipped: vec![] }
    );
    assert!(!old.exists());
    assert!(young.exists());
    assert!(outside.exists());
    assert_eq!(scratch.ctx.logs.len(), 1);
    assert_eq!(scratch.ctx.logs[0].level, Level::Info);
}

#[test]
fn returns_an_io_error_for_missing_data_folder() {
    let mut scratch = Scratch::new();
    fs::remove_dir(&scratch.ctx.data_dir).unwrap();
    assert!(matches!(
        scratch.watch(vec![scratch.root.clone()]),
        Err(Error::Io(_))
    ));
}
