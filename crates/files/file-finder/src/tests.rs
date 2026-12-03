use super::*;
use au_core::TestCtx;
use std::fs::{File, FileTimes};
use std::sync::atomic::{AtomicU64, Ordering};

struct Scratch {
    root: PathBuf,
    folder: PathBuf,
    ctx: TestCtx<Response>,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("au-file-finder-{}-{id}", std::process::id()));
            match fs::create_dir(&root) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                result => result.unwrap(),
            }
            let folder = root.join("input");
            fs::create_dir(&folder).unwrap();
            let ctx = TestCtx::new(root.join("data"));
            return Self { root, folder, ctx };
        }
    }

    fn write(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }

    fn find(&mut self, filters: Filters) -> Result<Response, Error> {
        run(
            Request::Find {
                folder: self.folder.clone(),
                filters,
            },
            &mut self.ctx,
        )
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

fn set_modified(path: &Path, time: SystemTime) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(time))
        .unwrap();
}

#[test]
fn lists_files_in_order_and_reads_fresh_on_repeated_job() {
    let mut scratch = Scratch::new();
    let second = scratch.write("z/second", "");
    let first = scratch.write("first", "");
    assert_eq!(
        scratch.find(Filters::default()).unwrap().paths,
        [first.clone(), second.clone()]
    );
    assert_eq!(scratch.ctx.progress_calls, 3);
    fs::remove_file(first).unwrap();
    assert_eq!(scratch.find(Filters::default()).unwrap().paths, [second]);
    assert_eq!(fs::read_dir(&scratch.ctx.data_dir).unwrap().count(), 0);
}

#[test]
fn matches_name_patterns_with_the_case_setting() {
    let mut scratch = Scratch::new();
    let upper = scratch.write("A-ä.md", "");
    let lower = scratch.write("sub/a-z.md", "");
    scratch.write("a-.md", "");
    scratch.write("a-two.txt", "");
    let filters = || Filters {
        name: Some("*a-?.md".into()),
        ..Filters::default()
    };
    assert_eq!(
        scratch.find(filters()).unwrap().paths,
        [upper, lower.clone()]
    );
    scratch
        .ctx
        .settings
        .insert("case_sensitive".into(), "true".into());
    assert_eq!(scratch.find(filters()).unwrap().paths, [lower]);
    scratch
        .ctx
        .settings
        .insert("case_sensitive".into(), "false".into());
    assert_eq!(scratch.find(filters()).unwrap().paths.len(), 2);
}

#[test]
fn combines_size_and_millisecond_bounds() {
    let mut scratch = Scratch::new();
    let time = UNIX_EPOCH + Duration::from_millis(1_700_000_000_123);
    let yes = scratch.write("match", "ok");
    set_modified(&yes, time);
    set_modified(&scratch.write("too-large", "three"), time);
    set_modified(&scratch.write("too-small", "x"), time);
    set_modified(
        &scratch.write("too-old", "ok"),
        time - Duration::from_millis(1),
    );
    set_modified(
        &scratch.write("too-new", "ok"),
        time + Duration::from_millis(1),
    );
    let actual = scratch
        .find(Filters {
            min_size: Some(2),
            max_size: Some(2),
            modified_after_ms: Some(1_700_000_000_123),
            modified_before_ms: Some(1_700_000_000_123),
            ..Filters::default()
        })
        .unwrap();
    assert_eq!(actual.paths, [yes]);
    assert!(actual.skipped.is_empty());
}

#[test]
fn finds_empty_files_only() {
    let mut scratch = Scratch::new();
    let empty = scratch.write("empty", "");
    scratch.write("full", "x");
    fs::create_dir(scratch.folder.join("empty-dir")).unwrap();
    assert_eq!(
        scratch
            .find(Filters {
                empty: true,
                ..Filters::default()
            })
            .unwrap()
            .paths,
        [empty]
    );
}

#[cfg(unix)]
#[test]
fn finds_broken_links_and_skips_links_with_unreadable_targets() {
    use std::os::unix::fs::symlink;

    let mut scratch = Scratch::new();
    scratch.write("target", "");
    let broken = scratch.folder.join("broken");
    symlink("missing", &broken).unwrap();
    let not_directory = scratch.folder.join("not-directory");
    symlink("target/child", &not_directory).unwrap();
    symlink("target", scratch.folder.join("valid")).unwrap();
    symlink(".", scratch.folder.join("valid-directory")).unwrap();
    let looped = scratch.folder.join("looped");
    symlink("looped", &looped).unwrap();

    let response = scratch
        .find(Filters {
            broken_link: true,
            ..Filters::default()
        })
        .unwrap();
    assert_eq!(response.paths, [broken, not_directory]);
    assert_eq!(response.skipped.len(), 1);
    assert_eq!(response.skipped[0].path, looped);
    assert_eq!(scratch.ctx.logs.len(), 1);
    assert_eq!(scratch.ctx.logs[0].level, Level::Yellow);
}

#[cfg(unix)]
#[test]
fn finds_odd_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let mut scratch = Scratch::new();
    let special = scratch.write("special", "");
    let writable = scratch.write("writable", "");
    fs::set_permissions(&special, fs::Permissions::from_mode(0o1755)).unwrap();
    fs::set_permissions(&writable, fs::Permissions::from_mode(0o666)).unwrap();
    fs::set_permissions(
        scratch.write("normal", ""),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert_eq!(
        scratch
            .find(Filters {
                odd_permissions: true,
                ..Filters::default()
            })
            .unwrap()
            .paths,
        [special, writable]
    );
}

#[cfg(unix)]
#[test]
fn finds_unportable_names_and_preserves_raw_paths() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let mut scratch = Scratch::new();
    let reserved = scratch.write("Lpt².txt", "");
    let punctuation = scratch.write("has:colon", "");
    let trailing = scratch.write("trailing.", "");
    let invalid = scratch.folder.join(OsStr::from_bytes(b"\xff"));
    fs::write(&invalid, "").unwrap();
    scratch.write("ordinary", "");
    scratch.write("COM0.txt", "");
    let response = scratch
        .find(Filters {
            name: Some("*".into()),
            unportable_name: true,
            ..Filters::default()
        })
        .unwrap();
    assert_eq!(response.paths, [reserved, punctuation, trailing, invalid]);
}

#[test]
fn cleans_old_temp_files_only_in_its_data_folder() {
    let mut scratch = Scratch::new();
    let data = &scratch.ctx.data_dir;
    let nested = data.join("nested");
    fs::create_dir(&nested).unwrap();
    let old = nested.join(".entry.tmp-old");
    let young = data.join(".entry.tmp-young");
    let other = data.join("entry.tmp-old");
    let outside = scratch.write(".entry.tmp-outside", "");
    for path in [&old, &young, &other] {
        fs::write(path, "").unwrap();
    }
    let stale = SystemTime::now() - Duration::from_secs(3_601);
    for path in [&old, &other, &outside] {
        set_modified(path, stale);
    }
    assert_eq!(scratch.find(Filters::default()).unwrap().paths, [outside]);
    assert!(!old.exists());
    assert!(young.is_file());
    assert!(other.is_file());
    assert_eq!(scratch.ctx.logs.len(), 1);
    assert_eq!(scratch.ctx.logs[0].level, Level::Info);
    assert!(scratch.ctx.logs[0].message.contains(".entry.tmp-old"));
}

#[test]
fn returns_a_setting_error() {
    let mut scratch = Scratch::new();
    scratch
        .ctx
        .settings
        .insert("case_sensitive".into(), "yes".into());
    assert!(
        matches!(scratch.find(Filters::default()), Err(Error::InvalidSetting { name: "case_sensitive", value }) if value == "yes")
    );
}

#[test]
fn returns_errors_for_reversed_bounds() {
    let mut scratch = Scratch::new();
    let size = Filters {
        min_size: Some(2),
        max_size: Some(1),
        ..Filters::default()
    };
    assert!(matches!(
        scratch.find(size),
        Err(Error::InvalidRange("size"))
    ));
    let time = Filters {
        modified_after_ms: Some(1),
        modified_before_ms: Some(-1),
        ..Filters::default()
    };
    assert!(matches!(
        scratch.find(time),
        Err(Error::InvalidRange("modified time"))
    ));
}

#[test]
fn returns_an_io_error_for_an_invalid_root() {
    let mut scratch = Scratch::new();
    scratch.folder = scratch.folder.join("missing");
    assert!(
        matches!(scratch.find(Filters::default()), Err(Error::Io { path, source }) if path == scratch.folder && source.kind() == io::ErrorKind::NotFound)
    );
}

#[test]
fn stops_before_searching_when_requested() {
    let mut scratch = Scratch::new();
    scratch.write("file", "");
    scratch.ctx.stop_after_emits = Some(0);
    assert_eq!(
        scratch.find(Filters::default()).unwrap(),
        Response::default()
    );
    assert_eq!(scratch.ctx.progress_calls, 0);
}
