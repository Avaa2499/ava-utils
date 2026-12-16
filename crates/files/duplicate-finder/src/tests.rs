use super::*;
use au_core::TestCtx;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::Mutex;

static SCRIPT_ACCESS: Mutex<()> = Mutex::new(());

struct Scratch {
    root: tempfile::TempDir,
    ctx: TestCtx<Response>,
}

impl Scratch {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let ctx = TestCtx::new(root.path().join("data"));
        Self { root, ctx }
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.root.path().join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    fn setting(&mut self, name: &str, value: &str) {
        self.ctx.settings.insert(name.into(), value.into());
    }

    fn script(&mut self, name: &str, script: &str) {
        let _lock = SCRIPT_ACCESS.lock().unwrap();
        let path = self.file(name, format!("#!/bin/sh\nset -eu\n{script}").as_bytes());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        self.setting(name, path.to_str().unwrap());
    }

    fn find(&mut self, files: &[PathBuf]) -> Result<Response, Error> {
        let _lock = SCRIPT_ACCESS.lock().unwrap();
        run(
            Request::Find {
                files: files.to_vec(),
            },
            &mut self.ctx,
        )
    }

    fn preview_tools(&mut self) {
        self.setting("strictness", "look-alike");
        self.script(
            "ffprobe",
            r#"printf '%s\n' '{"streams":[{"index":0,"codec_type":"video"}]}'"#,
        );
        self.script(
            "ffmpeg",
            r#"
previous=
scale=no
for arg do
    if [ "$previous" = "-i" ]; then input=$arg; fi
    if [ "$arg" = "scale=8:8" ]; then scale=yes; fi
    previous=$arg
done
test "$scale" = yes
case "$input" in
    *bad.ppm) printf 'broken preview' > "$arg"; exit ;;
    *small.ppm) printf 'P6\n1 1\n255\nabc' > "$arg"; exit ;;
    *a.ppm) gray='\144' ;;
    *b.ppm) gray='\160' ;;
    *c.ppm) gray='\174' ;;
    *) exit 5 ;;
esac
{
    printf 'P6\n8 8\n255\n'
    i=0
    while [ "$i" -lt 192 ]; do
        printf "$gray"
        i=$((i+1))
    done
} > "$arg"
"#,
        );
    }
}

#[test]
fn compares_sizes_before_hashing_and_runs_fresh_for_the_same_job() {
    let mut scratch = Scratch::new();
    let a = scratch.file("a", b"same");
    let b = scratch.file("b", b"same");
    let c = scratch.file("c", b"else");
    let unique_size = scratch.file("large", b"much larger");
    let files = [b.clone(), unique_size.clone(), c, a.clone()];
    let reply = scratch.find(&files).unwrap();
    assert_eq!(reply.groups, vec![vec![a, b.clone()]]);
    assert!(reply.hard_links.is_empty());
    assert!(reply.skipped.is_empty());
    let with_singleton = scratch.ctx.progress_calls;
    scratch.ctx.progress_calls = 0;
    let without_singleton = [files[0].clone(), files[2].clone(), files[3].clone()];
    scratch.find(&without_singleton).unwrap();
    assert_eq!(with_singleton, scratch.ctx.progress_calls + 1);
    fs::write(b, b"new!").unwrap();
    assert!(scratch.find(&files).unwrap().groups.is_empty());
    assert_eq!(fs::read_dir(&scratch.ctx.data_dir).unwrap().count(), 0);
}

#[test]
fn reports_hard_links_and_counts_each_file_once() {
    let mut scratch = Scratch::new();
    let a = scratch.file("a", b"same");
    let b = scratch.root.path().join("b");
    let c = scratch.file("c", b"same");
    fs::hard_link(&a, &b).unwrap();
    let alias = scratch.root.path().join("./a");
    let reply = scratch
        .find(&[a.clone(), b.clone(), c.clone(), alias])
        .unwrap();
    assert_eq!(reply.hard_links, vec![vec![a.clone(), b]]);
    assert_eq!(reply.groups, vec![vec![a, c]]);
}

#[test]
fn reports_missing_and_non_regular_files_and_keeps_going() {
    let mut scratch = Scratch::new();
    let a = scratch.file("a", b"");
    let b = scratch.file("b", b"");
    let missing = scratch.root.path().join("missing");
    let link = scratch.root.path().join("link");
    symlink(&a, &link).unwrap();
    let folder = scratch.root.path().join("folder");
    fs::create_dir(&folder).unwrap();
    let reply = scratch
        .find(&[
            a.clone(),
            missing.clone(),
            b.clone(),
            link.clone(),
            folder.clone(),
        ])
        .unwrap();
    assert_eq!(reply.groups, vec![vec![a, b]]);
    assert_eq!(
        reply
            .skipped
            .into_iter()
            .map(|file| file.path)
            .collect::<Vec<_>>(),
        [folder, link, missing],
    );
    assert_eq!(
        scratch
            .ctx
            .logs
            .iter()
            .filter(|line| line.level == Level::Yellow)
            .count(),
        3
    );
}

#[test]
fn groups_only_pairs_that_meet_the_image_threshold() {
    let mut scratch = Scratch::new();
    scratch.preview_tools();
    let a = scratch.file("a.ppm", b"P6\n1 1\n255\nddd");
    let b = scratch.file("b.ppm", b"P6\n2 1\n255\nmmmmmm");
    let c = scratch.file("c.ppm", b"P6\n1 1\n255\nvvv");
    let files = [c.clone(), b.clone(), a.clone()];
    assert_eq!(
        scratch.find(&files).unwrap().groups,
        vec![vec![a.clone(), b.clone()]]
    );
    scratch.setting("similarity", "100");
    assert!(scratch.find(&files).unwrap().groups.is_empty());
    scratch.setting("similarity", "0");
    assert_eq!(scratch.find(&files).unwrap().groups, vec![vec![a, b, c]]);
}

#[test]
fn reports_non_images_failed_conversions_and_bad_previews() {
    let mut scratch = Scratch::new();
    scratch.preview_tools();
    let bytes = b"P6\n1 1\n255\nabc";
    let good = scratch.file("a.ppm", bytes);
    let bad = scratch.file("bad.ppm", bytes);
    let fails = scratch.file("fails.ppm", bytes);
    let small = scratch.file("small.ppm", bytes);
    let text = scratch.file("text", b"just text");
    let reply = scratch
        .find(&[
            good,
            bad.clone(),
            fails.clone(),
            small.clone(),
            text.clone(),
        ])
        .unwrap();
    assert!(reply.groups.is_empty());
    assert_eq!(
        reply
            .skipped
            .into_iter()
            .map(|file| file.path)
            .collect::<Vec<_>>(),
        [bad, fails, small, text],
    );
    assert_eq!(
        scratch
            .ctx
            .logs
            .iter()
            .filter(|line| line.level == Level::Yellow)
            .count(),
        4
    );
}

#[test]
fn rejects_invalid_settings() {
    let mut scratch = Scratch::new();
    let file = scratch.file("file", b"");
    for (name, value) in [
        ("strictness", "approximate"),
        ("similarity", "101"),
        ("similarity", "near"),
        ("ffmpeg", ""),
        ("ffprobe", "invalid\0path"),
    ] {
        scratch.setting(name, value);
        let error = scratch.find(std::slice::from_ref(&file)).unwrap_err();
        assert!(
            matches!(error, Error::InvalidSetting { name: bad, value: input } if bad == name && input == value)
        );
        scratch.ctx.settings.remove(name);
    }
}

#[test]
fn stops_when_the_data_lock_is_held() {
    let mut scratch = Scratch::new();
    let file = scratch.file("file", b"");
    let data = scratch.ctx.data_dir.canonicalize().unwrap();
    let held = File::open(&data).unwrap();
    held.lock().unwrap();
    scratch.ctx.stop_after_emits = Some(0);
    let start = std::time::Instant::now();
    assert!(matches!(scratch.find(&[file]), Err(Error::Stopped)));
    assert!(start.elapsed() < Duration::from_secs(2));
    drop(held);
}

#[test]
fn rejects_empty_input_and_stops_when_asked() {
    let mut scratch = Scratch::new();
    assert!(matches!(scratch.find(&[]), Err(Error::NoFiles)));
    let file = scratch.file("file", b"");
    scratch.ctx.stop_after_emits = Some(0);
    assert!(matches!(scratch.find(&[file]), Err(Error::Stopped)));
}

#[test]
fn reports_data_folder_errors() {
    let mut scratch = Scratch::new();
    fs::remove_dir(&scratch.ctx.data_dir).unwrap();
    assert!(matches!(scratch.find(&[]), Err(Error::Io(_))));
}

#[test]
fn cleans_only_stale_temp_entries_in_its_own_folder() {
    let mut scratch = Scratch::new();
    let old = scratch.ctx.data_dir.join(".preview.tmp-old");
    let young = scratch.ctx.data_dir.join(".preview.tmp-young");
    let crashed = scratch.ctx.data_dir.join(".scan.tmp-crashed");
    let active = scratch.ctx.data_dir.join(".scan.tmp-active");
    let unrelated = scratch.ctx.data_dir.join("unrelated");
    let input = scratch.file(".input.tmp-old", b"");
    fs::write(&old, "").unwrap();
    fs::write(&young, "").unwrap();
    fs::create_dir(&crashed).unwrap();
    fs::create_dir(&active).unwrap();
    let active_lock = File::open(&active).unwrap();
    active_lock.lock().unwrap();
    fs::write(crashed.join("preview.ppm"), "").unwrap();
    fs::write(&unrelated, "").unwrap();
    for path in [&old, &crashed, &active, &unrelated, &input] {
        File::open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3601))
            .unwrap();
    }
    scratch.find(std::slice::from_ref(&input)).unwrap();
    assert!(!old.exists());
    assert!(!crashed.exists());
    assert!(active.exists());
    assert!(young.exists());
    assert!(unrelated.exists());
    assert!(input.exists());
    assert_eq!(scratch.ctx.logs.len(), 2);
    assert!(
        scratch
            .ctx
            .logs
            .iter()
            .all(|line| line.level == Level::Info)
    );
}
