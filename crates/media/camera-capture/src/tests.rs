use super::*;
use au_core::TestCtx;
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

static SCRIPT_ACCESS: Mutex<()> = Mutex::new(());

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let folder =
                std::env::temp_dir().join(format!("au-camera-{}-{id}", std::process::id()));
            match fs::create_dir(&folder) {
                Ok(()) => {
                    let mut ctx = TestCtx::new(folder);
                    let device = ctx.data_dir.join("fake camera");
                    fs::write(&device, b"camera").unwrap();
                    ctx.settings
                        .insert("camera_device".into(), device.to_str().unwrap().into());
                    return Self(ctx);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.data_dir.join(name)
    }

    fn setting(&mut self, name: &str, value: &str) {
        self.0.settings.insert(name.into(), value.into());
    }

    fn tool(&mut self, script: &str) {
        let path = self.path("fake ffmpeg");
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        fs::write(
            &path,
            format!("#!/bin/sh\nset -eu\ncd -- \"$(dirname -- \"$0\")\"\n{script}\n"),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        self.setting("ffmpeg", path.to_str().unwrap());
    }

    fn run(&mut self, request: Request) -> Result<Response, Error> {
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        run(request, &mut self.0)
    }

    fn photo(&mut self) -> Result<Response, Error> {
        self.run(Request::Photo { camera: None })
    }

    fn record(&self) -> PathBuf {
        self.path("jobs").join(jobs::key(&self.0.job_id))
    }

    fn assert_no_capture_or_temp(&self) {
        for folder in [&self.0.data_dir, &self.path("jobs")] {
            for entry in fs::read_dir(folder).unwrap() {
                let name = entry.unwrap().file_name().into_string().unwrap();
                assert!(
                    !name.contains(".tmp-") && !name.starts_with("capture-"),
                    "{name}"
                );
            }
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
}

#[test]
fn photo_uses_default_camera_and_replays_once() {
    let mut scratch = Scratch::new();
    scratch.0.job_id = "../photo".repeat(100);
    scratch.tool(
        r#"
        test "$7" = video4linux2
        test "$8" = -i
        test "$(cat "$9")" = camera
        test "${15}" = -frames:v
        test "${16}" = 1
        test "${18}" = mjpeg
        test "${20}" = image2
        printf x >> calls
        for output do :; done
        printf jpeg > "$output"
    "#,
    );
    let first = scratch.photo().unwrap();
    assert!(first.path.starts_with(&scratch.0.data_dir));
    assert_eq!(first.path.extension().unwrap(), "jpg");
    assert_eq!(fs::read(&first.path).unwrap(), b"jpeg");
    assert_eq!(
        fs::metadata(&first.path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(first, scratch.photo().unwrap());
    assert_eq!(fs::read(scratch.path("calls")).unwrap(), b"x");
    assert!(scratch.0.progress_calls > 0);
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
fn video_uses_requested_camera_and_exact_length() {
    let mut scratch = Scratch::new();
    let camera = scratch.path("other camera");
    fs::write(&camera, b"other").unwrap();
    scratch.tool(
        r#"
        test "$(cat "$9")" = other
        test "${15}" = -t
        test "${16}" = 2.045
        test "${18}" = mpeg4
        test "${20}" = mp4
        printf x >> calls
        printf video > "${21}"
    "#,
    );
    let request = || Request::Video {
        camera: Some(camera.clone()),
        length_ms: 2_045,
    };
    let reply = scratch.run(request()).unwrap();
    assert_eq!(reply.path.extension().unwrap(), "mp4");
    assert_eq!(fs::read(&reply.path).unwrap(), b"video");
    assert_eq!(scratch.run(request()).unwrap(), reply);
    assert_eq!(fs::read(scratch.path("calls")).unwrap(), b"x");
}

#[test]
fn manifest_camera_default_is_passed_without_opening_a_real_device() {
    let mut scratch = Scratch::new();
    scratch.0.settings.remove("camera_device");
    scratch.tool(
        r#"
        test "$9" = /dev/video0
        for output do :; done
        printf jpeg > "$output"
    "#,
    );
    scratch.photo().unwrap();
}

#[test]
fn rejects_bad_settings_and_inputs_before_launch() {
    let mut scratch = Scratch::new();
    for (name, value) in [
        ("ffmpeg", ""),
        ("ffmpeg", "bad\0path"),
        ("camera_device", "relative"),
        ("camera_device", "/bad\0path"),
        ("job_memory_days", "-1"),
        ("job_memory_days", "18446744073709551615"),
        ("capture_timeout_ms", "0"),
        ("capture_timeout_ms", "x"),
    ] {
        let old = scratch.0.settings.insert(name.into(), value.into());
        assert!(
            matches!(scratch.photo(), Err(Error::InvalidSetting { name: actual, .. }) if actual == name)
        );
        scratch.0.settings.remove(name);
        if let Some(old) = old {
            scratch.setting(name, &old);
        }
    }
    scratch.tool("touch called");
    for length_ms in [0, u64::MAX] {
        assert!(matches!(
            scratch.run(Request::Video { camera: None, length_ms }),
            Err(Error::InvalidLength(ms)) if ms == length_ms
        ));
    }
    for camera in ["relative", "/bad\0path"] {
        assert!(matches!(
            scratch.run(Request::Photo {
                camera: Some(camera.into())
            }),
            Err(Error::InvalidCamera(_))
        ));
    }
    assert!(!scratch.path("called").exists());
}

#[test]
fn missing_tool_can_retry_and_failed_tool_is_not_run_again() {
    let mut scratch = Scratch::new();
    let missing = scratch.path("missing");
    scratch.setting("ffmpeg", missing.to_str().unwrap());
    assert!(
        matches!(scratch.photo(), Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound)
    );
    assert!(!scratch.record().exists());
    scratch.tool(
        r#"
        for output do :; done
        printf partial > "$output"
        printf 'camera unavailable\n' >&2
        exit 19
    "#,
    );
    assert!(matches!(
        scratch.photo(),
        Err(Error::ToolFailed { status, detail }) if status.code() == Some(19) && detail == "camera unavailable"
    ));
    scratch.assert_no_capture_or_temp();
    scratch.tool("touch called");
    assert!(matches!(scratch.photo(), Err(Error::Interrupted)));
    assert!(!scratch.path("called").exists());
}

#[test]
fn rejects_empty_capture_and_cleans_temp_files() {
    let mut scratch = Scratch::new();
    scratch.tool("exit 0");
    assert!(matches!(scratch.photo(), Err(Error::EmptyCapture)));
    scratch.assert_no_capture_or_temp();
}

#[test]
fn stopping_before_launch_leaves_no_record() {
    let mut scratch = Scratch::new();
    scratch.tool("touch called");
    scratch.0.stop_after_emits = Some(0);
    assert!(matches!(scratch.photo(), Err(Error::Stopped)));
    assert!(!scratch.path("called").exists());
    assert!(!scratch.record().exists());
}

#[test]
fn stops_quickly_while_another_holder_has_the_lock() {
    let mut scratch = Scratch::new();
    let jobs = scratch.path("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let held = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(jobs.join(".lock"))
        .unwrap();
    held.lock().unwrap();
    scratch.0.stop_after_emits = Some(0);
    let start = std::time::Instant::now();
    assert!(matches!(scratch.photo(), Err(Error::Stopped)));
    assert!(start.elapsed() < Duration::from_secs(2));
    drop(held);
}

#[test]
fn timeout_kills_the_tool_and_discards_temp_files() {
    let mut scratch = Scratch::new();
    scratch.setting("capture_timeout_ms", "50");
    scratch.tool("while :; do :; done");
    assert!(matches!(scratch.photo(), Err(Error::TimedOut)));
    scratch.assert_no_capture_or_temp();
}

#[test]
fn rejects_damaged_or_unsafe_records() {
    let mut scratch = Scratch::new();
    fs::create_dir(scratch.path("jobs")).unwrap();
    for record in ["bad", r#"{"done":true,"name":"../../file.jpg"}"#] {
        fs::write(scratch.record(), record).unwrap();
        assert!(matches!(scratch.photo(), Err(Error::InvalidRecord)));
    }
}

#[test]
fn recovers_a_capture_published_before_its_record_was_completed() {
    let mut scratch = Scratch::new();
    fs::create_dir(scratch.path("jobs")).unwrap();
    let name = format!("capture-{}-1234-0.jpg", jobs::key(&scratch.0.job_id));
    let path = scratch.path(&name);
    jobs::store(&scratch.record(), &name, false).unwrap();
    fs::write(&path, b"photo").unwrap();
    assert_eq!(scratch.photo().unwrap(), Response { path: path.clone() });
    fs::remove_file(&path).unwrap();
    assert_eq!(scratch.photo().unwrap(), Response { path });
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
fn prunes_old_temps_and_expired_records_but_preserves_captures() {
    let mut scratch = Scratch::new();
    scratch.setting("job_memory_days", "2");
    scratch.tool(r#"for output do :; done; printf photo > "$output""#);
    let reply = scratch.photo().unwrap();
    age(&scratch.record(), 86_400);
    let old = [
        scratch.path(".capture.tmp-old"),
        scratch.path("jobs/.record.tmp-old"),
    ];
    let young = scratch.path(".capture.tmp-young");
    for path in old.iter().chain([&young]) {
        fs::write(path, "").unwrap();
    }
    for path in &old {
        age(path, 3_601);
    }

    assert_eq!(scratch.photo().unwrap(), reply);
    assert!(old.iter().all(|path| !path.exists()));
    assert!(young.is_file());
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

    age(&scratch.record(), 2 * 86_400 + 60);
    let fresh = scratch.photo().unwrap();
    assert_ne!(fresh, reply);
    assert!(reply.path.is_file() && fresh.path.is_file());
}
