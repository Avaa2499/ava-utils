use super::*;
use au_core::TestCtx;
use std::fs::{File, FileTimes};
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

static SCRIPT_ACCESS: Mutex<()> = Mutex::new(());

struct Scratch {
    ctx: TestCtx<Response>,
    tool: PathBuf,
    video: PathBuf,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "scene-splitter-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&root).unwrap();
        let tool = root.join("fake-ffmpeg");
        let video = root.join("clip with spaces.mkv");
        fs::write(&video, "input").unwrap();
        let ctx = TestCtx::new(root.join("data")).with_setting("ffmpeg", tool.to_str().unwrap());
        Self { ctx, tool, video }
    }

    fn script(&self, body: &str) {
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        fs::write(&self.tool, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&self.tool, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn run(&mut self) -> Result<Response, Error> {
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        run(
            Request::Detect {
                video: self.video.clone(),
            },
            &mut self.ctx,
        )
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(self.ctx.data_dir.parent().unwrap()).unwrap();
    }
}

const SCENES: &str = r#"
set -eu
test "$6 $7 $8" = "-protocol_whitelist file -i"
test "${9##*/}" = "clip with spaces.mkv"
test -f "$9"
test "${10} ${11}" = "-map 0:V:0"
case "${13}" in *"settb=1/1000"*"scene_score"*) ;; *) exit 89;; esac
test "${16} ${17} ${18}" = "-f null -"
printf '%s\n' 'frame:0    pts:-250    pts_time:-0.25' 'lavfi.scene_score=0' \
    'frame:1    pts:500     pts_time:0.5' 'lavfi.scene_score=0.30' \
    'frame:2    pts:984     pts_time:0.984' 'lavfi.scene_score=0.65' \
    'frame:3    pts:984     pts_time:0.984' 'lavfi.scene_score=0.99' \
    'frame:4    pts:4999999750 pts_time:4999999.75' 'lavfi.scene_score=0.95'
printf '%s\n' '[decoder] [warning] skipped a damaged frame' >&2
"#;

#[test]
fn detects_scene_offsets_with_default_threshold() {
    let mut scratch = Scratch::new();
    scratch.script(SCENES);
    let reply = scratch.run().unwrap();
    assert_eq!(reply.scene_starts_ms, [0, 1234, 5_000_000_000]);
    assert_eq!(
        reply.warnings,
        ["[decoder] [warning] skipped a damaged frame"]
    );
    assert_eq!(scratch.ctx.logs[0].level, Level::Yellow);
    assert_eq!(scratch.ctx.progress_calls, 5);
    assert!(!reply.stopped);
    assert!(scratch.ctx.emitted.is_empty());
    assert!(!scratch.ctx.data_dir.join("jobs").exists());
    assert_eq!(fs::read_to_string(&scratch.video).unwrap(), "input");
}

#[test]
fn reads_fresh_with_same_job_id_and_honors_threshold() {
    let mut scratch = Scratch::new();
    scratch.script(SCENES);
    assert_eq!(scratch.run().unwrap().scene_starts_ms.len(), 3);
    scratch.ctx.settings.insert("threshold".into(), "1".into());
    assert_eq!(scratch.run().unwrap().scene_starts_ms, [0]);
    assert_eq!(scratch.ctx.progress_calls, 10);
}

#[test]
fn rejects_bad_settings() {
    let mut scratch = Scratch::new();
    for value in ["NaN", "inf", "-0.1", "1.01", ""] {
        scratch
            .ctx
            .settings
            .insert("threshold".into(), value.into());
        assert!(matches!(
            scratch.run(),
            Err(Error::InvalidSetting {
                name: "threshold",
                ..
            })
        ));
    }
    scratch.ctx.settings.remove("threshold");
    for value in ["", " ", "a\0b"] {
        scratch.ctx.settings.insert("ffmpeg".into(), value.into());
        assert!(matches!(
            scratch.run(),
            Err(Error::InvalidSetting { name: "ffmpeg", .. })
        ));
    }
}

#[test]
fn reports_missing_input_and_rejects_directories() {
    let mut scratch = Scratch::new();
    scratch.video = scratch.ctx.data_dir.clone();
    assert!(matches!(scratch.run(), Err(Error::NotAFile(_))));
    scratch.video = scratch.video.join("missing");
    assert!(
        matches!(scratch.run(), Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound)
    );
}

#[test]
fn reports_missing_tool_and_tool_failure() {
    let mut scratch = Scratch::new();
    assert!(
        matches!(scratch.run(), Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound)
    );
    scratch.script("printf '%s\\n' '[error] video stream missing' >&2; exit 9");
    assert!(
        matches!(scratch.run(), Err(Error::ToolFailed { status, detail })
        if status.code() == Some(9) && detail == "[error] video stream missing")
    );
}

#[test]
fn rejects_bad_or_missing_scene_data() {
    let mut scratch = Scratch::new();
    scratch.script("exit 0");
    assert!(matches!(scratch.run(), Err(Error::NoFrames)));
    for body in [
        "echo 'frame:0 pts:NOPTS'",
        "echo 'frame:0 pts:0'",
        "echo 'lavfi.scene_score=0.7'",
        "echo 'frame:0 pts:0'; echo 'lavfi.scene_score=NaN'",
    ] {
        scratch.script(body);
        assert!(matches!(scratch.run(), Err(Error::InvalidOutput(_))));
    }
}

#[test]
fn removes_only_old_temp_files() {
    let mut scratch = Scratch::new();
    scratch.script(SCENES);
    let old = scratch.ctx.data_dir.join(".result.tmp-1");
    let young = scratch.ctx.data_dir.join(".result.tmp-2");
    let other = scratch.ctx.data_dir.join("result.tmp-3");
    let folder = scratch.ctx.data_dir.join(".result.tmp-folder");
    fs::create_dir(&folder).unwrap();
    for file in [&old, &other] {
        File::create(file)
            .unwrap()
            .set_times(
                FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(3_601)),
            )
            .unwrap();
    }
    fs::write(&young, "").unwrap();
    scratch.run().unwrap();
    assert!(!old.exists());
    assert!(young.exists() && other.exists() && folder.is_dir());
    assert_eq!(
        scratch
            .ctx
            .logs
            .iter()
            .filter(|line| line.level == Level::Info)
            .count(),
        1
    );
}

#[test]
fn stops_before_starting_a_tool() {
    let mut scratch = Scratch::new();
    scratch.ctx.stop_after_emits = Some(0);
    let reply = scratch.run().unwrap();
    assert!(reply.stopped);
    assert!(reply.scene_starts_ms.is_empty());
}
