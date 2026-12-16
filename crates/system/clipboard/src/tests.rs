use super::*;
use au_core::TestCtx;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime};

static SCRIPT_ACCESS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn locked_run(request: Request, ctx: &mut TestCtx<Response>) -> Result<Response, Error> {
    let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
    run(request, ctx)
}

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new(backend: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("au-clipboard-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(TestCtx::new(path).with_setting("backend", backend)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn tool(&mut self, name: &str, script: &str) {
        let path = self.0.data_dir.join(name);
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        fs::write(
            &path,
            format!("#!/bin/sh\nset -eu\ncd -- \"$(dirname -- \"$0\")\"\n{script}\n"),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        self.0
            .settings
            .insert(name.into(), path.to_str().unwrap().into());
    }

    fn write_text(&mut self, text: &str) -> Result<Response, Error> {
        locked_run(Request::Set(Content::Text(text.into())), &mut self.0)
    }

    fn read(&mut self) -> Result<Response, Error> {
        locked_run(Request::Read, &mut self.0)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.data_dir.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
}

#[test]
fn reads_wayland_text_fresh_without_adding_a_newline() {
    let mut scratch = Scratch::new("wayland");
    scratch.tool(
        "wl_paste",
        r#"
        case "$*" in
            '--list-types') printf 'image/png\ntext/plain;charset=utf-8\n' ;;
            '--no-newline --type text/plain;charset=utf-8') cat selection ;;
            *) exit 27 ;;
        esac
    "#,
    );
    for text in ["first\n", "a → b", ""] {
        fs::write(scratch.file("selection"), text).unwrap();
        assert_eq!(
            scratch.read().unwrap(),
            Response::Read(Content::Text(text.into()))
        );
    }
    assert!(scratch.0.progress_calls >= 6);
    assert!(scratch.0.emitted.is_empty());
}

#[test]
fn sets_wayland_text_once_for_a_job() {
    let mut scratch = Scratch::new("wayland");
    scratch.tool(
        "wl_copy",
        r#"
        [ "$*" = '--type text/plain;charset=utf-8' ]
        cat > selection
    "#,
    );
    scratch.0.job_id = "../text".into();
    assert_eq!(scratch.write_text("hello\n").unwrap(), Response::Set);
    assert_eq!(fs::read(scratch.file("selection")).unwrap(), b"hello\n");
    fs::write(scratch.file("selection"), "external").unwrap();
    assert_eq!(scratch.write_text("hello\n").unwrap(), Response::Set);
    assert_eq!(fs::read(scratch.file("selection")).unwrap(), b"external");
    assert_eq!(
        scratch
            .0
            .logs
            .iter()
            .filter(|line| line.level == Level::Info)
            .count(),
        1
    );
}

#[test]
fn round_trips_an_x11_image_once_for_a_job() {
    let mut scratch = Scratch::new("x11");
    scratch.tool(
        "xclip",
        r#"
        case "$*" in
            '-selection clipboard -in -silent -target image/png') cat > selection ;;
            '-selection clipboard -out -target TARGETS') printf 'TARGETS\nimage/png\n' ;;
            '-selection clipboard -out -target image/png') cat selection ;;
            *) exit 27 ;;
        esac
    "#,
    );
    let image = || Content::Image {
        media_type: "image/png".into(),
        bytes: vec![0x89, b'P', b'N', b'G', 0, 0xff],
    };
    assert_eq!(
        locked_run(Request::Set(image()), &mut scratch.0).unwrap(),
        Response::Set
    );
    assert_eq!(scratch.read().unwrap(), Response::Read(image()));
    fs::write(scratch.file("selection"), [0x42]).unwrap();
    assert_eq!(
        locked_run(Request::Set(image()), &mut scratch.0).unwrap(),
        Response::Set
    );
    assert_eq!(fs::read(scratch.file("selection")).unwrap(), [0x42]);
}

#[test]
fn uses_utf8_string_and_reads_legacy_x11_text() {
    let mut scratch = Scratch::new("x11");
    scratch.tool(
        "xclip",
        r#"
        case "$*" in
            '-selection clipboard -in -silent -target UTF8_STRING') cat > selection ;;
            '-selection clipboard -out -target TARGETS') printf 'TARGETS\nSTRING\n' ;;
            '-selection clipboard -out -target STRING') printf '\351' ;;
            *) exit 27 ;;
        esac
    "#,
    );
    assert_eq!(scratch.write_text("λ").unwrap(), Response::Set);
    assert_eq!(fs::read_to_string(scratch.file("selection")).unwrap(), "λ");
    assert_eq!(
        scratch.read().unwrap(),
        Response::Read(Content::Text("é".into()))
    );
}

#[test]
fn rejects_invalid_settings() {
    let mut scratch = Scratch::new("wayland");
    for (name, value) in [
        ("job_memory_days", "-1"),
        ("job_memory_days", "18446744073709551615"),
        ("backend", "unknown"),
        ("wl_copy", ""),
        ("wl_paste", "bad\0path"),
        ("xclip", ""),
    ] {
        scratch.0.settings.insert(name.into(), value.into());
        assert!(
            matches!(scratch.read(), Err(Error::InvalidSetting { name: bad, .. }) if bad == name)
        );
        scratch
            .0
            .settings
            .insert("backend".into(), "wayland".into());
        if name != "backend" {
            scratch.0.settings.remove(name);
        }
    }
}

#[test]
fn rejects_invalid_image_before_starting_tool() {
    let mut scratch = Scratch::new("wayland");
    scratch.tool("wl_copy", "touch invoked");
    for (media_type, bytes) in [("text/plain", vec![1]), ("image/png", vec![])] {
        let request = Request::Set(Content::Image {
            media_type: media_type.into(),
            bytes,
        });
        assert!(matches!(
            locked_run(request, &mut scratch.0),
            Err(Error::InvalidImage)
        ));
    }
    assert!(!scratch.file("invoked").exists());
}

#[test]
fn reports_unsupported_content_and_bad_utf8() {
    let mut scratch = Scratch::new("wayland");
    scratch.tool("wl_paste", "printf 'application/pdf\n'");
    assert!(matches!(scratch.read(), Err(Error::UnsupportedContent)));
    scratch.tool(
        "wl_paste",
        r#"
        if [ "$1" = --list-types ]; then
            printf 'text/plain\n'
        else
            printf '\377'
        fi
    "#,
    );
    assert!(matches!(scratch.read(), Err(Error::InvalidText(_))));
}

#[test]
fn failed_launch_can_retry() {
    let mut scratch = Scratch::new("wayland");
    scratch.0.settings.insert(
        "wl_copy".into(),
        scratch.file("missing").to_str().unwrap().into(),
    );
    assert!(
        matches!(scratch.write_text("hello"), Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound)
    );
    scratch.tool("wl_copy", "cat > selection");
    assert_eq!(scratch.write_text("hello").unwrap(), Response::Set);
}

#[test]
fn failed_tool_leaves_an_uncertain_attempt_that_does_not_run_again() {
    let mut scratch = Scratch::new("wayland");
    scratch.tool("wl_copy", "cat > selection\nexit 19");
    assert!(
        matches!(scratch.write_text("hello"), Err(Error::ToolFailed { status, .. }) if status.code() == Some(19))
    );
    fs::write(scratch.file("selection"), "external").unwrap();
    assert!(matches!(
        scratch.write_text("hello"),
        Err(Error::UncertainWrite)
    ));
    assert_eq!(fs::read(scratch.file("selection")).unwrap(), b"external");
}

#[test]
fn rejects_a_damaged_record() {
    let mut scratch = Scratch::new("wayland");
    scratch.tool("wl_copy", "cat > selection");
    scratch.write_text("hello").unwrap();
    fs::write(scratch.file("jobs/job-6a6f622d31"), "damaged").unwrap();
    assert!(matches!(
        scratch.write_text("again"),
        Err(Error::InvalidRecord)
    ));
    assert_eq!(fs::read(scratch.file("selection")).unwrap(), b"hello");
}

#[test]
fn stops_before_starting_tool() {
    let mut scratch = Scratch::new("wayland");
    scratch.tool("wl_paste", "touch invoked");
    scratch.0.stop_after_emits = Some(0);
    assert!(matches!(scratch.read(), Err(Error::Stopped)));
    assert!(!scratch.file("invoked").exists());
}

#[test]
fn stops_while_waiting_for_the_jobs_lock() {
    let mut scratch = Scratch::new("wayland");
    let jobs = scratch.file("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(jobs.join(".lock"))
        .unwrap();
    lock.lock().unwrap();
    scratch.0.stop_after_emits = Some(0);
    let start = Instant::now();
    assert!(matches!(scratch.read(), Err(Error::Stopped)));
    assert!(start.elapsed() < Duration::from_secs(2));
    drop(lock);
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
fn prunes_old_records_and_temp_files() {
    let mut scratch = Scratch::new("wayland");
    scratch.tool("wl_copy", "cat > selection");
    scratch
        .0
        .settings
        .insert("job_memory_days".into(), "2".into());
    scratch.write_text("first").unwrap();
    let record = scratch.file("jobs/job-6a6f622d31");
    age(&record, 2 * 86_400 + 60);
    let old = [
        scratch.file("jobs/.job.tmp-old"),
        scratch.file(".data.tmp-old"),
    ];
    let young = scratch.file("jobs/.job.tmp-young");
    for path in &old {
        fs::write(path, "").unwrap();
        age(path, 3_601);
    }
    fs::write(&young, "").unwrap();
    scratch.write_text("second").unwrap();
    assert_eq!(fs::read(scratch.file("selection")).unwrap(), b"second");
    assert!(old.iter().all(|path| !path.exists()));
    assert!(young.exists());
    assert_eq!(
        scratch
            .0
            .logs
            .iter()
            .filter(|line| line.level == Level::Info
                && line.message.starts_with("Removed old temp file"))
            .count(),
        2
    );
}
