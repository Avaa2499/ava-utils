use super::*;
use au_core::TestCtx;
use std::os::unix::fs::symlink;
use std::sync::atomic::{AtomicU64, Ordering};

struct Scratch {
    path: PathBuf,
    root: PathBuf,
    table: PathBuf,
    ctx: TestCtx<Response>,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("au-disk-usage-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => break path.canonicalize().unwrap(),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        };
        let root = path.join("scan");
        fs::create_dir(&root).unwrap();
        let table = path.join("mountinfo");
        fs::write(&table, "").unwrap();
        let ctx =
            TestCtx::new(path.join("data")).with_setting("mountinfo_path", table.to_str().unwrap());
        Self {
            path,
            root,
            table,
            ctx,
        }
    }

    fn run(&mut self) -> Result<Response, Error> {
        run(
            Request::Measure {
                folder: self.root.clone(),
            },
            &mut self.ctx,
        )
    }

    fn mounts(&self, paths: &[&Path]) {
        let mut contents = Vec::new();
        for (id, path) in paths.iter().enumerate() {
            contents.extend_from_slice(format!("{id} 1 0:1 / ").as_bytes());
            for byte in path.as_os_str().as_bytes() {
                match byte {
                    b' ' => contents.extend_from_slice(b"\\040"),
                    b'\t' => contents.extend_from_slice(b"\\011"),
                    b'\n' => contents.extend_from_slice(b"\\012"),
                    b'\\' => contents.extend_from_slice(b"\\134"),
                    byte => contents.push(*byte),
                }
            }
            contents.extend_from_slice(b" rw shared:1 - tmpfs none rw\n");
        }
        fs::write(&self.table, contents).unwrap();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
    }
}

#[test]
fn measures_nested_and_empty_folders_in_order() {
    let mut scratch = Scratch::new();
    fs::create_dir_all(scratch.root.join("a/nested")).unwrap();
    fs::create_dir(scratch.root.join("b")).unwrap();
    fs::create_dir(scratch.root.join("empty")).unwrap();
    fs::write(scratch.root.join("a/nested/one"), [0; 4]).unwrap();
    fs::write(scratch.root.join("a/two"), [0; 2]).unwrap();
    fs::write(scratch.root.join("b/three"), [0; 5]).unwrap();

    let result = scratch.run().unwrap();
    let expected =
        [("", 11), ("a", 6), ("b", 5), ("a/nested", 4), ("empty", 0)].map(|(path, bytes)| {
            FolderSize {
                path: scratch.root.join(path),
                bytes,
            }
        });
    assert_eq!(result.folders, expected);
    assert!(result.skipped.is_empty());
    assert!(!result.stopped);
    assert!(scratch.ctx.progress_calls >= 7);
}

#[test]
fn counts_hard_links_once_and_reads_fresh_with_the_same_job_id() {
    let mut scratch = Scratch::new();
    fs::create_dir(scratch.root.join("a")).unwrap();
    fs::create_dir(scratch.root.join("b")).unwrap();
    let original = scratch.root.join("b/file");
    let alias = scratch.root.join("a/link");
    fs::write(&original, [0; 3]).unwrap();
    fs::hard_link(&original, &alias).unwrap();
    let result = scratch.run().unwrap();
    assert_eq!(
        result.folders,
        [("", 3), ("a", 3), ("b", 0)].map(|(path, bytes)| FolderSize {
            path: scratch.root.join(path),
            bytes,
        })
    );

    let bytes = 5 * 1024_u64.pow(3);
    fs::OpenOptions::new()
        .write(true)
        .open(&original)
        .unwrap()
        .set_len(bytes)
        .unwrap();
    assert_eq!(scratch.run().unwrap().folders[0].bytes, bytes);
    assert!(!scratch.ctx.data_dir.join("jobs").exists());
}

#[test]
fn skips_mount_boundaries_by_default_and_crosses_on_request() {
    let mut scratch = Scratch::new();
    let mount = scratch.root.join("other drive\t\\\n");
    fs::create_dir(&mount).unwrap();
    fs::write(mount.join("file"), [0; 6]).unwrap();
    scratch.mounts(&[&mount]);
    let result = scratch.run().unwrap();
    assert_eq!(result.folders.len(), 1);
    assert_eq!(result.folders[0].bytes, 0);
    assert_eq!(result.skipped[0].path, mount);
    assert_eq!(result.drives[0].mount_point, mount);
    assert!(result.drives[0].total_bytes > 0);
    assert!(result.drives[0].used_bytes <= result.drives[0].total_bytes);
    assert_eq!(scratch.ctx.logs[0].level, Level::Yellow);

    scratch
        .ctx
        .settings
        .insert("cross_drives".into(), "true".into());
    let result = scratch.run().unwrap();
    assert_eq!(result.folders.len(), 2);
    assert!(result.folders.iter().all(|folder| folder.bytes == 6));
    assert!(result.skipped.is_empty());
}

#[test]
fn keeps_going_past_unreadable_mounts_and_invalid_records() {
    let mut scratch = Scratch::new();
    let missing = scratch.path.join("missing");
    scratch.mounts(&[&missing, &scratch.root]);
    use std::io::Write;
    fs::OpenOptions::new()
        .append(true)
        .open(&scratch.table)
        .unwrap()
        .write_all(b"invalid row\n")
        .unwrap();
    let result = scratch.run().unwrap();
    assert_eq!(result.drives.len(), 1);
    assert_eq!(result.drives[0].mount_point, scratch.root);
    assert_eq!(result.skipped.len(), 2);
    assert_eq!(result.skipped[0].path, scratch.table);
    assert_eq!(result.skipped[1].path, missing);
    assert!(
        scratch
            .ctx
            .logs
            .iter()
            .all(|line| line.level == Level::Yellow)
    );
}

#[test]
fn skips_a_symbolic_link_to_the_root() {
    let mut scratch = Scratch::new();
    let link = scratch.root.join("loop");
    symlink(&scratch.root, &link).unwrap();
    fs::write(scratch.root.join("file"), [0; 2]).unwrap();
    let result = scratch.run().unwrap();
    assert_eq!(result.folders.len(), 1);
    assert_eq!(result.folders[0].bytes, 2);
    assert_eq!(result.skipped[0].path, link);
    assert_eq!(scratch.ctx.logs[0].level, Level::Yellow);
}

#[test]
fn rejects_invalid_settings() {
    let mut scratch = Scratch::new();
    for (name, value) in [
        ("cross_drives", "yes"),
        ("mountinfo_path", "relative"),
        ("mountinfo_path", "/bad\0path"),
    ] {
        scratch.ctx.settings.insert(name.into(), value.into());
        assert!(
            matches!(scratch.run(), Err(Error::InvalidSetting { name: setting, .. }) if setting == name)
        );
        scratch.ctx.settings.remove(name);
    }
}

#[test]
fn returns_path_errors_for_unusable_inputs() {
    let mut scratch = Scratch::new();
    let missing = scratch.path.join("missing");
    let file = scratch.path.join("file");
    fs::write(&file, []).unwrap();
    for folder in [&missing, &file] {
        assert!(matches!(
            run(Request::Measure { folder: folder.clone() }, &mut scratch.ctx),
            Err(Error::Io { path, .. }) if path == *folder
        ));
    }

    fs::remove_file(&scratch.table).unwrap();
    assert!(matches!(scratch.run(), Err(Error::Io { path, .. }) if path == scratch.table));
}

#[test]
fn removes_only_stale_regular_temp_files_in_the_data_folder() {
    let mut scratch = Scratch::new();
    let stale = scratch.ctx.data_dir.join(".result.tmp-old");
    let young = scratch.ctx.data_dir.join(".result.tmp-young");
    let other = scratch.ctx.data_dir.join(".result.tmp-");
    let outside = scratch.root.join(".result.tmp-old");
    for path in [&stale, &young, &other, &outside] {
        fs::write(path, []).unwrap();
    }
    for path in [&stale, &other, &outside] {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3_650))
            .unwrap();
    }
    let link = scratch.ctx.data_dir.join(".result.tmp-link");
    symlink(&outside, &link).unwrap();
    scratch.run().unwrap();
    assert!(!stale.exists());
    assert!(young.is_file());
    assert!(other.is_file());
    assert!(outside.is_file());
    assert!(link.is_symlink());
    assert_eq!(scratch.ctx.logs.len(), 1);
    assert_eq!(scratch.ctx.logs[0].level, Level::Info);
}

#[test]
fn returns_early_when_stopping() {
    let mut scratch = Scratch::new();
    scratch.ctx.stop_after_emits = Some(0);
    fs::remove_dir(&scratch.root).unwrap();
    let result = scratch.run().unwrap();
    assert!(result.stopped);
    assert!(result.folders.is_empty());
    assert!(result.drives.is_empty());
    assert_eq!(scratch.ctx.progress_calls, 0);
}
