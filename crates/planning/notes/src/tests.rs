use super::*;
use au_core::TestCtx;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;

pub(super) struct Scratch(pub TestCtx<Response>);

impl Scratch {
    pub(super) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("au-notes-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(TestCtx::new(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn call(&mut self, id: &str, request: Request) -> Result<Response, Error> {
        self.0.job_id = id.into();
        run(request, &mut self.0)
    }

    fn folder(&self) -> PathBuf {
        self.0.data_dir.join("notes")
    }

    fn seed(&mut self) {
        self.call("seed", create("First", "original")).unwrap();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
}

fn create(title: &str, body: &str) -> Request {
    Request::Create {
        title: title.into(),
        body: body.into(),
    }
}

fn change(title: &str, new_title: Option<&str>, new_body: Option<&str>) -> Request {
    Request::Change {
        title: title.into(),
        new_title: new_title.map(str::to_owned),
        new_body: new_body.map(str::to_owned),
    }
}

fn delete(title: &str) -> Request {
    Request::Delete {
        title: title.into(),
    }
}

fn find_request(query: &str) -> Request {
    Request::FindByTitle {
        query: query.into(),
    }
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
fn creates_markdown_with_a_timestamp_and_log() {
    let mut scratch = Scratch::new();
    let response = scratch
        .call("create", create("First", "# Original\n"))
        .unwrap();
    let path = scratch.folder().join("First.md");
    assert_eq!(fs::read_to_string(&path).unwrap(), "# Original\n");
    assert_eq!(
        response,
        Response::Created {
            title: "First".into(),
            modified_ms: modified_ms(&fs::metadata(path).unwrap()).unwrap()
        }
    );
    assert_eq!(scratch.0.logs.len(), 1);
    assert_eq!(scratch.0.logs[0].level, Level::Info);
}

#[test]
fn rejects_existing_create() {
    let mut scratch = Scratch::new();
    scratch.seed();
    assert!(matches!(
        scratch.call("other", create("First", "new")),
        Err(Error::AlreadyExists(_))
    ));
    assert_eq!(
        fs::read_to_string(scratch.folder().join("First.md")).unwrap(),
        "original"
    );
}

#[test]
fn changes_body() {
    let mut scratch = Scratch::new();
    scratch.seed();
    assert!(
        matches!(scratch.call("change", change("First", None, Some("edited"))).unwrap(),
        Response::Changed { title, .. } if title == "First")
    );
    assert_eq!(
        fs::read_to_string(scratch.folder().join("First.md")).unwrap(),
        "edited"
    );
    assert_eq!(scratch.0.logs.len(), 2);
}

#[test]
fn renames_and_keeps_body() {
    let mut scratch = Scratch::new();
    scratch.seed();
    assert!(
        matches!(scratch.call("rename", change("First", Some("Other"), None)).unwrap(),
        Response::Renamed { old_title, title, .. } if old_title == "First" && title == "Other")
    );
    assert!(!scratch.folder().join("First.md").exists());
    assert_eq!(
        fs::read_to_string(scratch.folder().join("Other.md")).unwrap(),
        "original"
    );
    assert_eq!(scratch.0.logs.len(), 2);
}

#[test]
fn renaming_to_the_same_title_changes_only_the_body() {
    let mut scratch = Scratch::new();
    scratch.seed();
    assert!(
        matches!(scratch.call("same", change("First", Some("First"), Some("edited"))).unwrap(),
        Response::Changed { title, .. } if title == "First")
    );
    assert_eq!(
        fs::read_to_string(scratch.folder().join("First.md")).unwrap(),
        "edited"
    );
}

#[test]
fn rejects_existing_rename() {
    let mut scratch = Scratch::new();
    scratch.seed();
    scratch.call("other", create("Other", "second")).unwrap();
    assert!(matches!(
        scratch.call("rename", change("First", Some("Other"), Some("edited"))),
        Err(Error::AlreadyExists(_))
    ));
    assert_eq!(
        fs::read_to_string(scratch.folder().join("First.md")).unwrap(),
        "original"
    );
    assert_eq!(
        fs::read_to_string(scratch.folder().join("Other.md")).unwrap(),
        "second"
    );
}

#[test]
fn finds_title_substrings_only_and_reports_progress() {
    let mut scratch = Scratch::new();
    scratch
        .call("first", create("Alpha Notes", "body"))
        .unwrap();
    scratch.call("second", create("Beta", "ALPHA")).unwrap();
    fs::write(scratch.folder().join(".Alpha.md.tmp-young"), "temp").unwrap();
    fs::write(scratch.folder().join("Alpha.txt"), "text").unwrap();
    for (query, expected) in [
        ("pHa n", vec!["Alpha Notes"]),
        ("", vec!["Alpha Notes", "Beta"]),
    ] {
        let Response::Found { notes, unreadable } =
            scratch.call("find", find_request(query)).unwrap()
        else {
            panic!("expected search results")
        };
        assert_eq!(
            notes
                .iter()
                .map(|note| note.title.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(notes[0].body, "body");
        assert!(unreadable.is_empty());
    }
    assert_eq!(scratch.0.progress_calls, 8);
}

#[test]
fn deletes_by_exact_title() {
    let mut scratch = Scratch::new();
    scratch.seed();
    assert!(matches!(
        scratch.call("wrong-case", delete("first")),
        Err(Error::NotFound(_))
    ));
    assert_eq!(
        scratch.call("delete", delete("First")).unwrap(),
        Response::Deleted {
            title: "First".into()
        }
    );
    assert!(!scratch.folder().join("First.md").exists());
    assert_eq!(scratch.0.logs.len(), 2);
}

#[test]
fn rejects_missing_delete() {
    let mut scratch = Scratch::new();
    assert!(matches!(
        scratch.call("delete", delete("Absent")),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn rejects_bad_titles() {
    let mut scratch = Scratch::new();
    scratch.seed();
    for title in ["", "a/b", "a\0b", ".hidden", ".."] {
        for request in [
            create(title, ""),
            delete(title),
            change(title, None, None),
            change("First", Some(title), None),
        ] {
            assert!(matches!(
                scratch.call("bad", request),
                Err(Error::InvalidTitle(_))
            ));
        }
    }
}

#[test]
fn uses_relative_folder() {
    let mut scratch = Scratch::new();
    scratch
        .0
        .settings
        .insert("folder".into(), "custom/sub".into());
    scratch.seed();
    assert!(scratch.0.data_dir.join("custom/sub/First.md").is_file());
}

#[test]
fn uses_absolute_folder() {
    let mut scratch = Scratch::new();
    let folder = scratch.0.data_dir.join("absolute");
    scratch
        .0
        .settings
        .insert("folder".into(), folder.to_str().unwrap().into());
    scratch.seed();
    assert!(folder.join("First.md").is_file());
    assert!(!scratch.folder().exists());
}

#[test]
fn replays_create_without_replacing_external_edit() {
    let mut scratch = Scratch::new();
    let first = scratch.call("../create", create("First", "first")).unwrap();
    let note = scratch.folder().join("First.md");
    fs::write(&note, "external edit").unwrap();
    assert_eq!(
        scratch.call("../create", create("First", "first")).unwrap(),
        first
    );
    assert_eq!(fs::read_to_string(note).unwrap(), "external edit");
    assert_eq!(scratch.0.logs.len(), 1);
}

#[test]
fn replays_change_without_replacing_external_edit() {
    let mut scratch = Scratch::new();
    scratch.seed();
    let first = scratch
        .call("change", change("First", None, Some("edited")))
        .unwrap();
    let note = scratch.folder().join("First.md");
    fs::write(&note, "external edit").unwrap();
    assert_eq!(
        scratch
            .call("change", change("First", None, Some("edited")))
            .unwrap(),
        first
    );
    assert_eq!(fs::read_to_string(note).unwrap(), "external edit");
    assert_eq!(scratch.0.logs.len(), 2);
}

#[test]
fn replays_delete_without_deleting_replacement() {
    let mut scratch = Scratch::new();
    scratch.seed();
    let first = scratch.call("delete", delete("First")).unwrap();
    fs::write(scratch.folder().join("First.md"), "replacement").unwrap();
    assert_eq!(scratch.call("delete", delete("First")).unwrap(), first);
    assert_eq!(
        fs::read_to_string(scratch.folder().join("First.md")).unwrap(),
        "replacement"
    );
    assert_eq!(scratch.0.logs.len(), 2);
}

#[test]
fn prunes_expired_replies() {
    let mut scratch = Scratch::new();
    scratch
        .0
        .settings
        .insert("job_memory_days".into(), "2".into());
    scratch.seed();
    scratch.call("young", create("Young", "")).unwrap();
    let jobs = scratch.0.data_dir.join("jobs");
    let old = jobs.join(jobs::key("seed"));
    let young = jobs.join(jobs::key("young"));
    age(&old, 2 * 86_400 + 60);
    age(&young, 86_400);
    scratch.call("find", find_request("")).unwrap();
    assert!(!old.exists());
    assert!(young.is_file());
}

#[test]
fn removes_only_old_temp_files() {
    let mut scratch = Scratch::new();
    scratch.seed();
    let old = scratch.folder().join(".First.md.tmp-old");
    let young = scratch.folder().join(".First.md.tmp-young");
    fs::write(&old, "").unwrap();
    fs::write(&young, "").unwrap();
    age(&old, 3_601);
    scratch.call("find", find_request("")).unwrap();
    assert!(!old.exists());
    assert!(young.is_file());
    assert_eq!(scratch.0.logs.len(), 2);
    assert_eq!(scratch.0.logs[1].level, Level::Info);
    assert!(scratch.0.logs[1].message.contains(".First.md.tmp-old"));
}

#[test]
fn reports_an_unreadable_note_and_keeps_going() {
    let mut scratch = Scratch::new();
    scratch.seed();
    fs::write(scratch.folder().join("Bad.md"), [0xff]).unwrap();
    let Response::Found { notes, unreadable } = scratch.call("find", find_request("")).unwrap()
    else {
        panic!("expected search results")
    };
    assert_eq!(notes.len(), 1);
    assert_eq!(unreadable.len(), 1);
    assert_eq!(unreadable[0].title, "Bad");
    assert_eq!(scratch.0.logs[1].level, Level::Yellow);
}

#[test]
fn rejects_bad_setting() {
    let mut scratch = Scratch::new();
    scratch
        .0
        .settings
        .insert("job_memory_days".into(), "x".into());
    assert!(matches!(
        scratch.call("find", find_request("")),
        Err(Error::InvalidSetting {
            name: "job_memory_days",
            ..
        })
    ));
}

fn failed_journals(jobs: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(jobs)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with(".pending.failed-")
        })
        .collect();
    paths.sort();
    paths
}

#[test]
fn quarantines_a_damaged_pending_journal_and_carries_on() {
    let mut scratch = Scratch::new();
    let jobs = scratch.0.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();

    fs::write(jobs.join(".pending"), b"not a journal").unwrap();
    assert!(matches!(
        scratch.call("first", create("First", "one")).unwrap(),
        Response::Created { .. }
    ));
    assert!(!jobs.join(".pending").exists());
    let failed = failed_journals(&jobs);
    assert_eq!(failed.len(), 1);
    assert_eq!(fs::read(&failed[0]).unwrap(), b"not a journal");
    assert!(scratch.0.logs.iter().any(|line| line.level == Level::Red));

    fs::write(jobs.join(".pending"), b"broken again").unwrap();
    assert!(matches!(
        scratch.call("second", create("Second", "two")).unwrap(),
        Response::Created { .. }
    ));
    let failed = failed_journals(&jobs);
    assert_eq!(failed.len(), 2);
    assert_ne!(failed[0], failed[1]);
    assert!(
        failed
            .iter()
            .any(|path| fs::read(path).unwrap() == b"broken again")
    );
}

#[test]
fn keeps_pending_on_a_transient_error() {
    let mut scratch = Scratch::new();
    let jobs = scratch.0.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    fs::write(jobs.join(".pending"), b"not a journal").unwrap();
    let mut permissions = fs::metadata(&jobs).unwrap().permissions();
    permissions.set_mode(0o000);
    fs::set_permissions(&jobs, permissions).unwrap();
    if fs::read(jobs.join(".pending")).is_ok() {
        // Root ignores the mode; skip.
        let mut permissions = fs::metadata(&jobs).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&jobs, permissions).unwrap();
        return;
    }
    assert!(matches!(
        jobs::recover(&jobs, &mut scratch.0),
        Err(Error::Io(_))
    ));
    let mut permissions = fs::metadata(&jobs).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&jobs, permissions).unwrap();
    assert_eq!(fs::read(jobs.join(".pending")).unwrap(), b"not a journal");
}

#[test]
fn keeps_a_temp_file_named_by_a_failed_journal() {
    let mut scratch = Scratch::new();
    let jobs = scratch.0.data_dir.join("jobs");
    let folder = scratch.folder();
    fs::create_dir_all(&folder).unwrap();
    fs::create_dir_all(&jobs).unwrap();
    let folder = folder.canonicalize().unwrap();
    let temp = folder.join(".First.md.tmp-kept");
    fs::write(&temp, "staged").unwrap();
    age(&temp, 3_601);
    let record = [
        b"job-00".as_slice(),
        folder.as_os_str().as_bytes(),
        b"First",
        b"",
        b"",
        temp.as_os_str().as_bytes(),
        b"",
        b"0",
    ]
    .join(&0);
    fs::write(jobs.join(".pending.failed-1"), record).unwrap();

    scratch.call("find", find_request("")).unwrap();
    assert!(temp.is_file());
}

#[test]
fn a_held_lock_does_not_block_a_stopped_job() {
    let mut scratch = Scratch::new();
    let jobs = scratch.0.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let held = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(jobs.join(".lock"))
        .unwrap();
    held.lock().unwrap();
    scratch.0.stop_after_emits = Some(0);
    let started = std::time::Instant::now();
    assert!(matches!(
        scratch.call("create", create("First", "")),
        Err(Error::Stopped)
    ));
    assert!(started.elapsed() < Duration::from_secs(2));
    held.unlock().unwrap();
}
