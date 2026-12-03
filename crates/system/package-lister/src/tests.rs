use super::*;
use au_core::TestCtx;
use rusqlite::Connection;
use std::collections::HashMap;
use std::fs::{File, FileTimes};
use std::os::unix::fs::symlink;
use std::sync::atomic::{AtomicU64, Ordering};
use zgvariant::serialized::Context;
use zgvariant::{LE, Variant, to_bytes};

struct Scratch {
    root: PathBuf,
    ctx: TestCtx<Response>,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("au-package-lister-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => break path,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        };
        let ctx = TestCtx::new(root.join("data"))
            .with_setting("rpm_db", root.join("rpm ?#%.sqlite").to_str().unwrap())
            .with_setting("flatpak_system_dir", root.join("system").to_str().unwrap())
            .with_setting("flatpak_user_dir", root.join("user").to_str().unwrap());
        Self { root, ctx }
    }

    fn db(&self) -> Connection {
        let db = Connection::open(self.root.join("rpm ?#%.sqlite")).unwrap();
        db.execute(
            "CREATE TABLE Packages (hnum INTEGER PRIMARY KEY, blob BLOB)",
            [],
        )
        .unwrap();
        db
    }

    fn deploy(&self, branch: &str, commit: &str, version: Option<&str>) -> PathBuf {
        let branch = self.root.join(branch);
        let checkout = branch.join(commit);
        fs::create_dir_all(&checkout).unwrap();
        let mut metadata = HashMap::<&str, Variant<'_>>::new();
        if let Some(version) = version {
            metadata.insert("appdata-version", Variant::from(version));
        }
        metadata.insert("previous-ids", Variant::from(vec!["org.old.App"]));
        let bytes = to_bytes(
            Context::new(LE, 0),
            &(
                "flathub",
                commit,
                Vec::<&str>::new(),
                123u64.to_be(),
                metadata,
            ),
        )
        .unwrap();
        let file = checkout.join("deploy");
        fs::write(&file, bytes.bytes()).unwrap();
        symlink(commit, branch.join("active")).unwrap();
        file
    }

    fn run(&mut self) -> Result<Response, Error> {
        run(Request::List, &mut self.ctx)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

fn header(name: &str, version: &str, epoch: Option<u32>) -> Vec<u8> {
    let mut data = Vec::new();
    let mut index = Vec::new();
    let mut tag = |tag: u32, kind: u32, bytes: &[u8]| {
        for number in [tag, kind, data.len() as u32, 1] {
            index.extend(number.to_be_bytes());
        }
        data.extend_from_slice(bytes);
    };
    tag(1000, 6, format!("{name}\0").as_bytes());
    tag(1001, 6, format!("{version}\0").as_bytes());
    tag(1002, 6, b"2.fc44\0");
    if name != "gpg-pubkey" {
        tag(1022, 6, b"x86_64\0");
    }
    if let Some(epoch) = epoch {
        tag(1003, 4, &epoch.to_be_bytes());
    }
    let mut blob = Vec::new();
    blob.extend(((index.len() / 16) as u32).to_be_bytes());
    blob.extend((data.len() as u32).to_be_bytes());
    blob.extend(index);
    blob.extend(data);
    blob
}

#[test]
fn lists_rpms_and_active_flatpak_apps_and_runtimes() {
    let mut scratch = Scratch::new();
    let db = scratch.db();
    for (name, epoch) in [("zlib", None), ("curl", Some(3))] {
        db.execute(
            "INSERT INTO Packages (blob) VALUES (?1)",
            [header(name, "1.2", epoch)],
        )
        .unwrap();
    }
    db.execute(
        "INSERT INTO Packages (blob) VALUES (?1)",
        [header("gpg-pubkey", "1", None)],
    )
    .unwrap();
    scratch.deploy(
        "system/app/org.example.App/x86_64/stable",
        "commit-one",
        Some("2.5"),
    );
    scratch.deploy(
        "user/app/org.example.App/x86_64/stable",
        "commit-two",
        Some("2.6"),
    );
    scratch.deploy(
        "user/runtime/org.example.Platform/aarch64/25.08",
        "commit-three",
        None,
    );
    fs::create_dir_all(
        scratch
            .root
            .join("system/app/org.example.Old/x86_64/stable/old"),
    )
    .unwrap();

    let result = scratch.run().unwrap();
    assert!(result.unreadable.is_empty(), "{:?}", result.unreadable);
    assert_eq!(
        result.rpms[0],
        Rpm {
            name: "curl".into(),
            arch: "x86_64".into(),
            epoch: 3,
            version: "1.2".into(),
            release: "2.fc44".into(),
        }
    );
    assert_eq!(result.rpms[1].epoch, 0);
    assert_eq!(result.rpms.len(), 2);
    assert_eq!(result.flatpaks.len(), 3);
    assert_eq!(result.flatpaks[0].installation, Installation::System);
    assert_eq!(result.flatpaks[0].kind, FlatpakKind::App);
    assert_eq!(result.flatpaks[0].version.as_deref(), Some("2.5"));
    assert_eq!(result.flatpaks[1].version.as_deref(), Some("2.6"));
    assert_eq!(result.flatpaks[1].installation, Installation::User);
    assert_eq!(result.flatpaks[2].kind, FlatpakKind::Runtime);
    assert_eq!(result.flatpaks[2].branch, "25.08");
    assert_eq!(result.flatpaks[2].commit, "commit-three");
    assert_eq!(result.flatpaks[2].version, None);
    assert!(scratch.ctx.progress_calls >= 5);
    assert!(scratch.ctx.emitted.is_empty());
}

#[test]
fn reads_live_wal_and_refreshes_on_the_same_job_id() {
    let mut scratch = Scratch::new();
    let db = scratch.db();
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    let wal = scratch.root.join("rpm ?#%.sqlite-wal");
    let main = scratch.root.join("rpm ?#%.sqlite");
    for version in ["1", "2"] {
        db.execute("DELETE FROM Packages", []).unwrap();
        db.execute(
            "INSERT INTO Packages (blob) VALUES (?1)",
            [header("curl", version, None)],
        )
        .unwrap();
        let before = (fs::read(&wal).unwrap(), fs::read(&main).unwrap());
        let result = scratch.run().unwrap();
        assert!(result.unreadable.is_empty(), "{:?}", result.unreadable);
        assert_eq!(result.rpms[0].version, version);
        assert!(before == (fs::read(&wal).unwrap(), fs::read(&main).unwrap()));
    }
    assert!(!scratch.ctx.data_dir.join("jobs").exists());
}

#[test]
fn skips_corrupt_rows_and_deployments() {
    let mut scratch = Scratch::new();
    let db = scratch.db();
    db.execute(
        "INSERT INTO Packages (blob) VALUES (x'00'), ('not a blob')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO Packages (blob) VALUES (?1)",
        [header("curl", "1", None)],
    )
    .unwrap();
    let bad = scratch.deploy("system/app/org.example.Bad/x86_64/stable", "bad", None);
    fs::write(&bad, b"broken").unwrap();
    scratch.deploy(
        "system/app/org.example.Good/x86_64/stable",
        "good",
        Some("3"),
    );
    let result = scratch.run().unwrap();
    assert_eq!(result.rpms.len(), 1);
    assert_eq!(result.flatpaks.len(), 1);
    assert_eq!(result.unreadable.len(), 3);
    assert!(result.unreadable.iter().any(|item| item.path == bad));
    assert!(
        scratch
            .ctx
            .logs
            .iter()
            .all(|line| line.level == Level::Yellow)
    );
    assert_eq!(scratch.ctx.logs.len(), 3);
}

#[test]
fn reports_unreadable_sources_and_keeps_other_results() {
    let mut scratch = Scratch::new();
    fs::create_dir(scratch.root.join("system")).unwrap();
    fs::write(scratch.root.join("system/app"), "").unwrap();
    scratch.deploy("user/app/org.example.App/x86_64/stable", "good", None);
    let result = scratch.run().unwrap();
    assert!(result.rpms.is_empty());
    assert_eq!(result.flatpaks.len(), 1);
    assert_eq!(result.unreadable.len(), 2);
    assert_eq!(scratch.ctx.logs.len(), 2);
}

#[test]
fn rejects_each_invalid_path_setting() {
    for name in ["rpm_db", "flatpak_system_dir", "flatpak_user_dir"] {
        let mut scratch = Scratch::new();
        scratch.ctx.settings.insert(name.into(), "relative".into());
        let error = scratch.run().unwrap_err();
        assert_eq!(error, Error::InvalidPathSetting(name));
        assert!(error.to_string().contains(name));
    }
}

#[test]
fn only_removes_old_matching_regular_files() {
    let mut scratch = Scratch::new();
    scratch.db();
    let data = &scratch.ctx.data_dir;
    for name in [
        ".result.tmp-old",
        ".result.tmp-young",
        "result.tmp-old",
        ".result.tmp-",
    ] {
        let file = File::create(data.join(name)).unwrap();
        if name != ".result.tmp-young" {
            file.set_times(
                FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(3601)),
            )
            .unwrap();
        }
    }
    let old = data.join(".result.tmp-old");
    let young = data.join(".result.tmp-young");
    let visible = data.join("result.tmp-old");
    let no_id = data.join(".result.tmp-");
    let link = data.join(".result.tmp-link");
    symlink(&visible, &link).unwrap();

    assert!(scratch.run().unwrap().unreadable.is_empty());
    assert!(!old.exists());
    assert!(young.is_file() && visible.is_file() && no_id.is_file() && link.is_symlink());
    assert_eq!(scratch.ctx.logs.len(), 1);
    assert_eq!(scratch.ctx.logs[0].level, Level::Info);
}

#[test]
fn stops_before_reading_sources() {
    let mut scratch = Scratch::new();
    scratch.ctx.stop_after_emits = Some(0);
    assert_eq!(scratch.run().unwrap(), Response::default());
    assert!(scratch.ctx.logs.is_empty());
    assert_eq!(scratch.ctx.progress_calls, 0);
}
