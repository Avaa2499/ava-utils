use super::*;
use au_core::TestCtx;
use std::fs::{File, FileTimes};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

static SCRIPT_ACCESS: Mutex<()> = Mutex::new(());

const REPORT: &str = r#"#!/bin/sh
set -eu
test "$1" = -hide_banner
test "$9" = -i
test -f "${10}"
test "${12}" = 0:a:0
test "${14}" = 'asetpts=N/SR/TB,ebur128,silencedetect=noise=-50dB:d=0.2'
test "${17}" = -
cat >&2 <<'REPORT'
[Parsed_ebur128_1 @ address] t: 0.0999773 TARGET:-23 LUFS M:-120.7 S:-120.7 I:-70.0 LUFS
[Parsed_ebur128_1 @ address] t: 0.399977 TARGET:-23 LUFS M: -22.1 S:-120.7 I:-22.1 LUFS
[Parsed_ebur128_1 @ address] t: 2.999977 TARGET:-23 LUFS M: -23.1 S: -22.9 I:-22.5 LUFS
[Parsed_silencedetect_2 @ address] silence_start: 3.125
[Parsed_silencedetect_2 @ address] silence_end: 3.5 | silence_duration: 0.375
[Parsed_ebur128_1 @ address] Summary:

  Integrated loudness:
    I: -22.5 LUFS
    Threshold: -32.5 LUFS

  Loudness range:
    LRA: 1.5 LU
REPORT
"#;

struct Fixture {
    ctx: TestCtx<Response>,
    input: PathBuf,
    tool: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "au-loudness-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let ctx = TestCtx::new(dir.join("data"));
        let input = dir.join("a file.wav");
        fs::write(&input, b"input").unwrap();
        let tool = dir.join("fake-ffmpeg");
        let ctx = ctx.with_setting("ffmpeg", tool.to_str().unwrap());
        Self { ctx, input, tool }
    }

    fn script(&self, script: &str) {
        let _guard = SCRIPT_ACCESS.lock().unwrap();
        fs::write(&self.tool, script).unwrap();
        fs::set_permissions(&self.tool, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn measure(&mut self) -> Result<Response, Error> {
        let _guard = SCRIPT_ACCESS.lock().unwrap();
        run(
            Request::Measure {
                input: self.input.clone(),
            },
            &mut self.ctx,
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(self.ctx.data_dir.parent().unwrap()).unwrap();
    }
}

#[test]
fn measures_all_fields_and_reads_fresh_on_repeat() {
    let mut test = Fixture::new();
    test.script(REPORT);
    let reply = test.measure().unwrap();
    assert_eq!(reply.integrated_lufs, -22.5);
    assert_eq!(reply.loudness_range_lu, 1.5);
    assert_eq!(
        reply.timeline,
        [
            LoudnessSample {
                offset_ms: 100,
                momentary_lufs: None,
                short_term_lufs: None
            },
            LoudnessSample {
                offset_ms: 400,
                momentary_lufs: Some(-22.1),
                short_term_lufs: None
            },
            LoudnessSample {
                offset_ms: 3000,
                momentary_lufs: Some(-23.1),
                short_term_lufs: Some(-22.9)
            },
        ]
    );
    assert_eq!(
        reply.silences,
        [Silence {
            start_offset_ms: 3125,
            end_offset_ms: 3500
        }]
    );
    assert_eq!(test.ctx.progress_calls, 4);
    assert_eq!(fs::read(&test.input).unwrap(), b"input");
    test.script(&REPORT.replace("-22.5", "-19.5"));
    assert_eq!(test.measure().unwrap().integrated_lufs, -19.5);
    assert!(!test.ctx.data_dir.join("jobs").exists());
}

#[test]
fn accepts_short_audio_without_full_windows() {
    let mut test = Fixture::new();
    test.script("#!/bin/sh\nprintf ' I: -70.0 LUFS\n LRA: 0.0 LU\n' >&2\n");
    let reply = test.measure().unwrap();
    assert_eq!(reply.integrated_lufs, -70.0);
    assert!(reply.timeline.is_empty());
    assert!(reply.silences.is_empty());
}

#[test]
fn rejects_bad_executable_settings() {
    let mut test = Fixture::new();
    for value in ["", " ", "bad\0tool"] {
        test.ctx.settings.insert("ffmpeg".into(), value.into());
        assert!(matches!(test.measure(), Err(Error::InvalidSetting(_))));
    }
}

#[test]
fn reports_missing_input_and_rejects_directories() {
    let mut test = Fixture::new();
    fs::remove_file(&test.input).unwrap();
    assert!(
        matches!(test.measure(), Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound)
    );
    fs::create_dir(&test.input).unwrap();
    assert!(matches!(test.measure(), Err(Error::NotAFile(_))));
}

#[test]
fn reports_launch_and_decode_errors() {
    let mut test = Fixture::new();
    assert!(matches!(test.measure(), Err(Error::Launch(_))));
    test.script("#!/bin/sh\nprintf 'No audio stream\n' >&2\nexit 1\n");
    assert!(matches!(
        test.measure(),
        Err(Error::Decode { status, detail }) if status.code() == Some(1) && detail == "No audio stream"
    ));
}

#[test]
fn rejects_invalid_reports() {
    let mut test = Fixture::new();
    for script in [
        "#!/bin/sh\nexit 0\n",
        "#!/bin/sh\nprintf ' I: NaN LUFS\n LRA: 0.0 LU\n' >&2\n",
        "#!/bin/sh\nprintf '[Parsed_silencedetect_2 @ address] silence_start: 3\n I: -24 LUFS\n LRA: 0 LU\n' >&2\n",
        "#!/bin/sh\nprintf '[Parsed_ebur128_1 @ address] t: 3 M: -23 S: ?\n I: -24 LUFS\n LRA: 0 LU\n' >&2\n",
    ] {
        test.script(script);
        assert!(matches!(test.measure(), Err(Error::InvalidReport)));
    }
}

#[test]
fn stops_before_starting_the_default_tool() {
    let mut test = Fixture::new();
    test.ctx.settings.clear();
    test.ctx.stop_after_emits = Some(0);
    assert!(matches!(test.measure(), Err(Error::Stopped)));
}

fn make_old(path: &Path) {
    let file = File::create(path).unwrap();
    let old = SystemTime::now() - Duration::from_secs(3_601);
    file.set_times(FileTimes::new().set_modified(old)).unwrap();
}

#[test]
fn removes_only_old_temp_files_and_logs_once() {
    let mut test = Fixture::new();
    let old = test.ctx.data_dir.join(".old.tmp-job");
    let recent = test.ctx.data_dir.join(".recent.tmp-job");
    let unrelated = test.ctx.data_dir.join(".unrelated");
    make_old(&old);
    make_old(&unrelated);
    File::create(&recent).unwrap();
    test.script(REPORT);
    test.measure().unwrap();
    assert!(!old.exists());
    assert!(recent.exists() && unrelated.exists());
    assert_eq!(test.ctx.logs.len(), 1);
    assert_eq!(test.ctx.logs[0].level, Level::Info);
}
