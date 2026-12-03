use super::*;
use au_core::TestCtx;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

const DATE: &str = "2024-01-15T12:00:00";
const DELETED_MS: i64 = 1_705_320_000_000;

struct Scratch {
    root: PathBuf,
    ctx: TestCtx<Response>,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = env::temp_dir().join(format!("au-trash-lister-{}-{id}", std::process::id()));
            match fs::create_dir(&root) {
                Ok(()) => {
                    let ctx = TestCtx::new(root.join("data"))
                        .with_setting("home_trash", "")
                        .with_setting("drives", "")
                        .with_setting("timezone", "UTC");
                    return Self { root, ctx };
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn setting(&mut self, name: &str, value: impl AsRef<str>) {
        self.ctx.settings.insert(name.into(), value.as_ref().into());
    }

    fn home(&mut self) -> PathBuf {
        let home = self.root.join("home-trash");
        self.setting("home_trash", home.to_str().unwrap());
        home
    }

    fn list(&mut self) -> Response {
        run(Request::List, &mut self.ctx).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

fn item(trash: &Path, name: &str, contents: impl AsRef<[u8]>) -> PathBuf {
    let files = trash.join("files");
    let info = trash.join("info");
    fs::create_dir_all(&files).unwrap();
    fs::create_dir_all(&info).unwrap();
    fs::write(files.join(name), "").unwrap();
    let path = info.join(format!("{name}.trashinfo"));
    fs::write(&path, contents).unwrap();
    path
}

fn record(path: &str) -> String {
    format!("[Trash Info]\nPath={path}\nDeletionDate={DATE}\n")
}

#[test]
fn reads_home_trash_fresh_on_repeated_job() {
    let mut scratch = Scratch::new();
    let home = scratch.home();
    let contents = format!(
        "[Trash Info]\r\nPath=/old/My%20file+%FF\r\nIgnored=anything\r\nPath=/wrong\r\nDeletionDate={DATE}\r\nDeletionDate=wrong\r\n"
    );
    item(&home, "renamed", contents);
    let trashed_path = home.join("files/renamed");
    fs::remove_file(&trashed_path).unwrap();
    symlink("missing-target", &trashed_path).unwrap();
    let reply = scratch.list();
    assert_eq!(
        reply.items,
        vec![TrashItem {
            trashed_path,
            original_path: OsString::from_vec(b"/old/My file+\xff".to_vec()).into(),
            deleted_ms: DELETED_MS,
        }]
    );
    assert!(reply.unreadable.is_empty());
    let directory = home.join("files/folder");
    item(&home, "folder", record("relative/folder"));
    fs::remove_file(&directory).unwrap();
    fs::create_dir_all(directory.join("nested")).unwrap();
    let reply = scratch.list();
    assert_eq!(reply.items.len(), 2);
    assert_eq!(reply.items[0].trashed_path, directory);
    assert_eq!(
        reply.items[0].original_path,
        scratch.root.join("relative/folder")
    );
    assert!(scratch.ctx.progress_calls >= 3);
    assert!(!scratch.ctx.data_dir.join("jobs").exists());
}

#[test]
fn reads_both_drive_layouts_and_converts_local_time() {
    let mut scratch = Scratch::new();
    let drive = scratch.root.join("drive");
    let uid = rustix::process::getuid().as_raw();
    let shared = drive.join(".Trash");
    item(&shared.join(uid.to_string()), "one", record("folder/one"));
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o1777)).unwrap();
    item(&drive.join(format!(".Trash-{uid}")), "two", record("two"));
    item(
        &shared.join((u64::from(uid) + 1).to_string()),
        "other",
        record("other"),
    );
    let drive_setting = format!("{}:{}", drive.display(), drive.display());
    scratch.setting("drives", drive_setting);
    scratch.setting("timezone", "America/New_York");

    let reply = scratch.list();
    assert!(reply.unreadable.is_empty());
    assert_eq!(reply.items.len(), 2);
    assert!(
        reply
            .items
            .iter()
            .all(|entry| entry.deleted_ms == DELETED_MS + 18_000_000)
    );
    assert!(
        reply
            .items
            .iter()
            .any(|entry| entry.original_path == drive.join("folder/one"))
    );
    assert!(
        reply
            .items
            .iter()
            .any(|entry| entry.original_path == drive.join("two"))
    );
}

#[test]
fn finds_mounted_drives_and_decodes_mount_escapes() {
    let mut scratch = Scratch::new();
    let drive = scratch.root.join("some drive\twith\nback\\slash");
    let uid = rustix::process::getuid().as_raw();
    item(&drive.join(format!(".Trash-{uid}")), "file", record("file"));
    let mounts = scratch.root.join("mountinfo");
    let encoded = drive
        .to_str()
        .unwrap()
        .replace('\\', "\\134")
        .replace(' ', "\\040")
        .replace('\t', "\\011")
        .replace('\n', "\\012");
    fs::write(
        &mounts,
        format!("bad line\n2 1 8:1 / {encoded} rw - ext4 /dev/demo rw\n"),
    )
    .unwrap();
    scratch.ctx.settings.remove("drives");
    scratch.setting("mountinfo", mounts.to_str().unwrap());

    let reply = scratch.list();
    assert_eq!(reply.items.len(), 1);
    assert_eq!(reply.items[0].original_path, drive.join("file"));
    assert_eq!(reply.unreadable.len(), 1);
    assert_eq!(reply.unreadable[0].path, mounts);
    fs::remove_file(&mounts).unwrap();
    let reply = scratch.list();
    assert!(reply.items.is_empty());
    assert_eq!(reply.unreadable[0].path, mounts);
}

#[test]
fn skips_insecure_shared_trash_but_reads_private_trash() {
    let mut scratch = Scratch::new();
    let drive = scratch.root.join("drive");
    let uid = rustix::process::getuid().as_raw();
    let shared = drive.join(".Trash");
    item(&shared.join(uid.to_string()), "shared", record("shared"));
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).unwrap();
    item(
        &drive.join(format!(".Trash-{uid}")),
        "private",
        record("private"),
    );
    scratch.setting("drives", drive.to_str().unwrap());

    let reply = scratch.list();
    assert_eq!(reply.items.len(), 1);
    assert_eq!(reply.unreadable[0].path, shared);

    let elsewhere = scratch.root.join("elsewhere");
    fs::rename(&shared, &elsewhere).unwrap();
    fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o1777)).unwrap();
    symlink(elsewhere, &shared).unwrap();
    let reply = scratch.list();
    assert_eq!(reply.items.len(), 1);
    assert_eq!(reply.unreadable[0].path, shared);
}

#[test]
fn reports_missing_and_invalid_records_without_stopping_the_scan() {
    let mut scratch = Scratch::new();
    let home = scratch.home();
    item(&home, "valid", record("/old/valid"));
    let missing = item(&home, "missing", "");
    fs::remove_file(&missing).unwrap();
    let linked = item(&home, "linked", "");
    fs::remove_file(&linked).unwrap();
    symlink(home.join("info/valid.trashinfo"), linked).unwrap();
    item(&home, "header", "Path=/bad");
    item(
        &home,
        "path",
        format!("[Trash Info]\nDeletionDate={DATE}\n"),
    );
    item(&home, "traversal", record("one/%2E%2E/other"));
    item(&home, "escape", record("/old/%xz"));
    item(&home, "empty", record(""));
    item(&home, "nul", record("/old/%00"));
    item(&home, "missing-date", "[Trash Info]\nPath=/old\n");
    item(
        &home,
        "format",
        "[Trash Info]\nPath=/old\nDeletionDate=20240115\n",
    );
    item(
        &home,
        "calendar",
        "[Trash Info]\nPath=/old\nDeletionDate=2024-02-30T12:00:00\n",
    );
    fs::write(home.join("info/orphan.trashinfo"), record("/old/orphan")).unwrap();

    let reply = scratch.list();
    assert_eq!(reply.items.len(), 1);
    assert_eq!(reply.unreadable.len(), 11);
    assert!(reply.unreadable.iter().any(|entry| entry.path == missing));
    assert_eq!(scratch.ctx.logs.len(), 11);
    assert!(
        scratch
            .ctx
            .logs
            .iter()
            .all(|log| log.level == Level::Yellow)
    );
}

#[test]
fn rejects_bad_settings() {
    let mut scratch = Scratch::new();
    for (name, value) in [
        ("home_trash", "relative"),
        ("home_trash", "/nul\0"),
        ("drives", "/valid::/also-valid"),
        ("drives", "relative"),
        ("mountinfo", ""),
        ("mountinfo", "relative"),
        ("timezone", "Invalid/Zone"),
    ] {
        scratch.setting(name, value);
        assert!(matches!(
            run(Request::List, &mut scratch.ctx),
            Err(Error::InvalidSetting { name: field, value: rejected })
                if field == name && rejected == value
        ));
        scratch.setting(
            name,
            match name {
                "mountinfo" => "/proc/self/mountinfo",
                "timezone" => "UTC",
                _ => "",
            },
        );
    }
}

#[test]
fn cleans_old_temp_files_only_in_its_own_folder() {
    let mut scratch = Scratch::new();
    let home = scratch.home();
    fs::create_dir(&home).unwrap();
    let old = scratch.ctx.data_dir.join(".result.tmp-old");
    let recent = scratch.ctx.data_dir.join(".result.tmp-recent");
    let external = home.join(".result.tmp-external");
    let ordinary = scratch.ctx.data_dir.join("result.tmp-old");
    let link = scratch.ctx.data_dir.join(".result.tmp-link");
    for path in [&old, &recent, &external, &ordinary] {
        fs::write(path, "").unwrap();
    }
    for path in [&old, &external, &ordinary] {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3_601))
            .unwrap();
    }
    symlink(&external, &link).unwrap();
    assert_eq!(scratch.list(), Response::default());
    assert!(!old.exists());
    assert!(recent.exists() && external.exists() && ordinary.exists() && link.is_symlink());
    assert_eq!(scratch.ctx.logs.len(), 1);
    assert_eq!(scratch.ctx.logs[0].level, Level::Info);
}

#[test]
fn stops_before_reading_sources() {
    let mut scratch = Scratch::new();
    let home = scratch.home();
    item(&home, "trashed", record("/trashed"));
    scratch.ctx.stop_after_emits = Some(0);
    assert_eq!(scratch.list(), Response::default());
    assert_eq!(scratch.ctx.progress_calls, 0);
}

#[test]
fn uses_environment_defaults() {
    const CHILD: &str = "AU_TRASH_LISTER_TEST_DEFAULTS";
    let mut scratch = Scratch::new();
    if let Some(mode) = env::var_os(CHILD) {
        scratch.ctx.settings.remove("home_trash");
        scratch.ctx.settings.remove("timezone");
        if mode == "bad-tz" {
            assert!(matches!(
                run(Request::List, &mut scratch.ctx),
                Err(Error::LocalTimeZone(_))
            ));
            return;
        }
        let response = scratch.list();
        assert_eq!(response.items.len(), 1);
        assert_eq!(response.items[0].deleted_ms, DELETED_MS);
        assert_eq!(response.items[0].original_path, Path::new("/").join(mode));
        return;
    }

    let home = scratch.root.join("home");
    let xdg = scratch.root.join("xdg");
    item(
        &home.join(".local/share/Trash"),
        "fallback",
        record("/fallback"),
    );
    item(&xdg.join("Trash"), "xdg", record("/xdg"));
    for (mode, data, zone) in [
        ("xdg", xdg.as_os_str(), "UTC"),
        ("fallback", std::ffi::OsStr::new("ignored-relative"), "UTC"),
        ("bad-tz", xdg.as_os_str(), "Invalid/Zone"),
    ] {
        let output = Command::new(env::current_exe().unwrap())
            .args(["--exact", "tests::uses_environment_defaults"])
            .env(CHILD, mode)
            .env("HOME", &home)
            .env("XDG_DATA_HOME", data)
            .env("TZ", zone)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}
