use super::*;
use au_core::TestCtx;
use std::fs::{File, FileTimes};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

static TOOL_ACCESS: Mutex<()> = Mutex::new(());

struct Scratch {
    ctx: TestCtx<Response>,
    file: PathBuf,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let folder = std::env::temp_dir().join(format!(
            "au-player-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&folder).unwrap();
        let file = folder.join("sample.mkv");
        fs::write(&file, "timeline").unwrap();
        let library = folder.join("fake-mpv.so");
        let ctx = TestCtx::new(folder).with_setting("libmpv_path", library.to_str().unwrap());
        Self { ctx, file }
    }

    fn backend(&self) {
        let _access = TOOL_ACCESS.lock().unwrap();
        let source = self.ctx.data_dir.join("mpv.c");
        fs::write(&source, include_str!("fake_mpv.c")).unwrap();
        let output = Command::new("cc")
            .env("CCACHE_DISABLE", "1")
            .args(["-shared", "-fPIC", "-o"])
            .arg(&self.ctx.settings["libmpv_path"])
            .arg(source)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn play(&mut self, captions: Option<Captions>) -> Result<Response, Error> {
        run(
            Request::Play {
                file: self.file.clone(),
                start_ms: 1_234,
                captions,
            },
            &mut self.ctx,
        )
    }

    fn jobs(&self) -> PathBuf {
        self.ctx.data_dir.join("jobs")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.ctx.data_dir).unwrap();
    }
}

#[test]
fn plays_pauses_resumes_seeks_and_stops_at_end() {
    let mut scratch = Scratch::new();
    scratch.backend();
    let captions = scratch.ctx.data_dir.join("captions.srt");
    fs::write(&captions, "captions").unwrap();
    let reply = scratch.play(Some(Captions::Subtitles(captions))).unwrap();
    assert_eq!(reply.action, Action::Stopped);
    assert_eq!(reply.position_ms, 45_125);
    assert!(reply.warnings.is_empty());
    assert!(reply.time_ms > 0);
    let activity: Vec<_> = scratch
        .ctx
        .emitted
        .iter()
        .map(|event| (&event.action, event.position_ms))
        .collect();
    assert_eq!(
        activity,
        [
            (&Action::Played, 1_234),
            (&Action::Paused, 1_734),
            (&Action::Played, 1_734),
            (&Action::Skipped { from_ms: 1_734 }, 10_125),
        ]
    );
    assert!(scratch.ctx.progress_calls >= activity.len());
    assert!(
        scratch
            .ctx
            .logs
            .iter()
            .all(|entry| entry.level == Level::Info)
    );
}

#[test]
fn attaches_synced_lyrics_and_reports_a_manual_stop() {
    let mut scratch = Scratch::new();
    scratch.backend();
    fs::write(&scratch.file, "stop").unwrap();
    let lyrics = scratch.ctx.data_dir.join("lyrics.lrc");
    fs::write(&lyrics, "[00:01.00] words").unwrap();
    let reply = scratch.play(Some(Captions::Lyrics(lyrics))).unwrap();
    assert_eq!(reply.position_ms, 10_125);
    assert!(reply.warnings.is_empty());
}

#[test]
fn honours_a_stop_while_playing_and_before_starting() {
    let mut scratch = Scratch::new();
    scratch.backend();
    scratch.ctx.stop_after_emits = Some(1);
    let reply = scratch.play(None).unwrap();
    assert_eq!(reply.action, Action::Stopped);
    assert_eq!(reply.position_ms, 1_234);
    assert_eq!(scratch.ctx.emitted.len(), 1);
    scratch.ctx.job_id = "already stopping".into();
    scratch
        .ctx
        .settings
        .insert("libmpv_path".into(), "/missing/backend".into());
    assert_eq!(scratch.play(None).unwrap().position_ms, 1_234);
    assert_eq!(scratch.ctx.emitted.len(), 1);
}

#[test]
fn replays_completed_job_without_starting_again() {
    let mut scratch = Scratch::new();
    scratch.backend();
    let reply = scratch.play(None).unwrap();
    fs::remove_file(&scratch.file).unwrap();
    scratch.ctx.emitted.clear();
    assert_eq!(scratch.play(None).unwrap(), reply);
    assert!(scratch.ctx.emitted.is_empty());
}

#[test]
fn does_not_replay_an_interrupted_session() {
    let mut scratch = Scratch::new();
    fs::create_dir(scratch.jobs()).unwrap();
    let key = jobs::key(&scratch.ctx.job_id);
    let message = "playback was interrupted".to_owned();
    jobs::save(&scratch.jobs().join(key), &Err(message.clone())).unwrap();
    assert!(matches!(scratch.play(None), Err(Error::Playback(error)) if error == message));
    assert!(scratch.ctx.emitted.is_empty());
}

#[test]
fn reports_missing_and_rejected_captions_as_warnings() {
    let mut scratch = Scratch::new();
    scratch.backend();
    let captions = scratch.ctx.data_dir.join("caption.srt");
    let missed = scratch
        .play(Some(Captions::Subtitles(captions.clone())))
        .unwrap();
    assert_eq!(missed.warnings.len(), 1);
    fs::write(&captions, "!").unwrap();
    scratch.ctx.job_id = "reject captions".into();
    let rejected = scratch.play(Some(Captions::Subtitles(captions))).unwrap();
    assert_eq!(rejected.warnings.len(), 1);
    assert_eq!(
        scratch
            .ctx
            .logs
            .iter()
            .filter(|entry| entry.level == Level::Yellow)
            .count(),
        2
    );
}

#[test]
fn returns_input_and_backend_errors() {
    let mut scratch = Scratch::new();
    assert!(
        matches!(scratch.play(None), Err(Error::Playback(error)) if error.starts_with("load "))
    );
    fs::remove_file(&scratch.file).unwrap();
    assert!(
        matches!(scratch.play(None), Err(Error::Input { source, .. }) if source.kind() == io::ErrorKind::NotFound)
    );
    fs::create_dir(&scratch.file).unwrap();
    assert!(
        matches!(scratch.play(None), Err(Error::Input { source, .. }) if source.kind() == io::ErrorKind::InvalidInput)
    );
}

#[test]
fn returns_and_retains_command_and_event_errors() {
    let mut scratch = Scratch::new();
    scratch.backend();
    for (input, expected) in [
        ("!", "loadfile"),
        ("error", "fake media decode error"),
        ("queue", "overflowed"),
    ] {
        scratch.ctx.job_id = input.into();
        fs::write(&scratch.file, input).unwrap();
        let error = scratch.play(None).unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
        fs::remove_file(&scratch.file).unwrap();
        assert_eq!(scratch.play(None).unwrap_err().to_string(), error);
    }
}

#[test]
fn rejects_bad_settings() {
    let mut scratch = Scratch::new();
    for invalid in ["-1", "many", "18446744073709551615"] {
        scratch
            .ctx
            .settings
            .insert("job_memory_days".into(), invalid.into());
        assert!(matches!(
            scratch.play(None),
            Err(Error::InvalidSetting {
                name: "job_memory_days",
                ..
            })
        ));
    }
    scratch.ctx.settings.remove("job_memory_days");
    for invalid in ["", "relative/path", "lib\0bad"] {
        scratch
            .ctx
            .settings
            .insert("libmpv_path".into(), invalid.into());
        assert!(matches!(
            scratch.play(None),
            Err(Error::InvalidSetting {
                name: "libmpv_path",
                ..
            })
        ));
    }
}

#[test]
fn removes_old_temps_and_prunes_replies_using_retention_setting() {
    let mut scratch = Scratch::new();
    fs::create_dir(scratch.jobs()).unwrap();
    let old_root = scratch.ctx.data_dir.join(".player.tmp-1");
    let old_jobs = scratch.jobs().join(".job-00.tmp-1");
    let old_record = scratch.jobs().join(jobs::key(&scratch.ctx.job_id));
    let fresh = scratch.jobs().join(".job-01.tmp-2");
    let other = scratch.jobs().join("keep");
    for path in [&old_root, &old_jobs, &old_record, &other] {
        let file = File::create(path).unwrap();
        file.set_times(
            FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(172_800)),
        )
        .unwrap();
    }
    fs::write(&fresh, "").unwrap();
    // The default keeps a two-day-old reply, so its malformed data is read.
    assert!(matches!(scratch.play(None), Err(Error::Record(_))));
    assert!(old_record.exists());
    assert!(!old_root.exists());
    assert!(!old_jobs.exists());
    assert!(fresh.exists());
    assert_eq!(
        scratch
            .ctx
            .logs
            .iter()
            .filter(|entry| entry.level == Level::Info)
            .count(),
        2
    );

    scratch
        .ctx
        .settings
        .insert("job_memory_days".into(), "1".into());
    scratch.backend();
    scratch.play(None).unwrap();
    assert!(old_record.exists());
    assert!(other.exists());
}

#[test]
fn reports_busy_and_filesystem_errors() {
    let mut scratch = Scratch::new();
    fs::write(scratch.jobs(), "not a folder").unwrap();
    assert!(matches!(scratch.play(None), Err(Error::Io(_))));
    fs::remove_file(scratch.jobs()).unwrap();
    fs::create_dir(scratch.jobs()).unwrap();
    let _lock = jobs::lock(&scratch.jobs()).unwrap();
    assert!(matches!(scratch.play(None), Err(Error::Busy)));
}
