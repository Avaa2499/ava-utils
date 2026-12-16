use super::*;
use au_core::TestCtx;
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

static SCRIPT_ACCESS: Mutex<()> = Mutex::new(());

const PROBE: &str = r#"printf '%s\n' '{"streams":[{"index":0,"codec_type":"video"},{"index":1,"codec_type":"audio"},{"index":2,"codec_type":"audio"},{"index":3,"codec_type":"subtitle","codec_name":"subrip"},{"index":4,"codec_type":"subtitle","codec_name":"hdmv_pgs_subtitle"}],"format":{"duration":"10.125000"}}'"#;
const ENCODE: &str = r#"
printf '%s\n' "$@" >> calls
for target do :; done
printf 'converted' > "$target"
printf 'out_time_us=2000000\nprogress=end\n' >&2
"#;

pub(super) struct Scratch(pub TestCtx<Response>);

impl Scratch {
    pub(super) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("au-media-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => {
                    fs::write(path.join("input.mkv"), "source").unwrap();
                    let mut scratch = Self(TestCtx::new(path));
                    scratch.tool("ffprobe", PROBE);
                    scratch.tool("ffmpeg", ENCODE);
                    return scratch;
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.data_dir.join(name)
    }

    fn tool(&mut self, name: &str, body: &str) {
        let _guard = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.file(name);
        fs::write(
            &path,
            format!("#!/bin/sh\nset -eu\ncd -- \"$(dirname -- \"$0\")\"\n{body}\n"),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        self.0
            .settings
            .insert(name.into(), path.to_str().unwrap().into());
    }

    pub(super) fn call(&mut self, request: Request) -> Result<Response, Error> {
        let _guard = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        run(request, &mut self.0)
    }

    fn input(&self) -> PathBuf {
        self.file("input.mkv")
    }

    fn convert(&self, output: &str) -> Request {
        Request::Convert {
            input: self.input(),
            output: output.into(),
            options: ConvertOptions::default(),
        }
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.file("calls")).unwrap()
    }

    fn replay(&mut self, request: impl Fn(&Self) -> Request) -> Response {
        let reply = self.call(request(self)).unwrap();
        let calls = self.calls();
        for file in &reply.files {
            assert_eq!(fs::read(file).unwrap(), b"converted");
            fs::write(file, b"external change").unwrap();
        }
        fs::remove_file(self.input()).unwrap();
        assert_eq!(self.call(request(self)).unwrap(), reply);
        assert_eq!(self.calls(), calls);
        for file in &reply.files {
            assert_eq!(fs::read(file).unwrap(), b"external change");
        }
        reply
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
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
fn converts_and_replays_with_all_copy_options() {
    let mut scratch = Scratch::new();
    let original = fs::read(scratch.input()).unwrap();
    let reply = scratch.replay(|s| Request::Convert {
        input: s.input(),
        output: "small.mp4".into(),
        options: ConvertOptions {
            size: Some((320, 240)),
            clip: Some(TimeRange {
                start_ms: 1200,
                end_ms: 3400,
            }),
            drop_metadata: true,
            volume_db: Some(-2.5),
            subtitles: None,
        },
    });
    assert_eq!(reply.files, [scratch.file("output/small.mp4")]);
    let calls = scratch.calls();
    assert!(calls.contains("-ss\n1.200\n"));
    assert!(calls.contains("-t\n2.200\n"));
    assert!(calls.contains("scale=320:240,sidedata=mode=delete"));
    assert!(calls.contains("-map_metadata:s\n-1\n-map_chapters\n-1"));
    assert!(calls.contains("-af\nvolume=-2.5dB"));
    assert_eq!(original, b"source");
    assert!(scratch.0.progress_calls >= 3);
    assert_eq!(scratch.0.logs.last().unwrap().level, Level::Info);
}

#[test]
fn burns_subtitles_at_the_original_time_and_adds_switchable_tracks() {
    let mut scratch = Scratch::new();
    let subtitles = scratch.file("a:b's [line].srt");
    fs::write(&subtitles, "subtitle").unwrap();
    for (id, mode, expected) in [
        (
            "burn",
            Subtitles::BurnIn(subtitles.clone()),
            "setpts=PTS+1.200/TB,subtitles=filename=",
        ),
        (
            "track",
            Subtitles::Track(subtitles.clone()),
            "-map\n1:s:0\n-c:s\nmov_text",
        ),
    ] {
        scratch.0.job_id = id.into();
        scratch
            .call(Request::Convert {
                input: scratch.input(),
                output: format!("{id}.mp4"),
                options: ConvertOptions {
                    clip: Some(TimeRange {
                        start_ms: 1200,
                        end_ms: 3400,
                    }),
                    subtitles: Some(mode),
                    ..Default::default()
                },
            })
            .unwrap();
        assert!(scratch.calls().contains(expected), "{}", scratch.calls());
    }
    assert_eq!(fs::read(subtitles).unwrap(), b"subtitle");
}

#[test]
fn seeks_into_short_video_and_replays_the_frame() {
    let mut scratch = Scratch::new();
    scratch.tool("ffprobe", "printf '%s' '{\"streams\":[{\"index\":4,\"codec_type\":\"video\"}],\"format\":{\"duration\":\"2.835\"}}'");
    let reply = scratch.replay(|s| Request::Frame {
        input: s.input(),
        output: "still.png".into(),
    });
    assert_eq!(reply.files, [scratch.file("output/still.png")]);
    assert!(scratch.calls().contains("-ss\n0.283\n"));
    assert!(scratch.calls().contains("-map\n0:4\n-frames:v\n1\n"));
}

#[test]
fn extracts_each_stream_reports_bitmap_subtitles_and_replays() {
    let mut scratch = Scratch::new();
    let reply = scratch.replay(|s| Request::Extract {
        input: s.input(),
        prefix: "part".into(),
    });
    assert_eq!(
        reply.files,
        [
            scratch.file("output/part-video-0.mkv"),
            scratch.file("output/part-audio-1.mka"),
            scratch.file("output/part-audio-2.mka"),
            scratch.file("output/part-subtitle-3.srt"),
        ]
    );
    assert_eq!(reply.skipped.len(), 1);
    assert_eq!(scratch.0.logs[0].level, Level::Yellow);
    assert!(scratch.calls().contains("-map\n0:3\n-c\nsrt"));
}

#[test]
fn removes_overlapping_ranges_and_replays() {
    let mut scratch = Scratch::new();
    scratch.replay(|s| Request::RemoveRanges {
        input: s.input(),
        output: "removed.mkv".into(),
        ranges: vec![
            TimeRange {
                start_ms: 3000,
                end_ms: 5000,
            },
            TimeRange {
                start_ms: 2000,
                end_ms: 4000,
            },
            TimeRange {
                start_ms: 8000,
                end_ms: 10125,
            },
        ],
    });
    let calls = scratch.calls();
    assert!(calls.contains("trim=start=0.000:end=2.000"));
    assert!(calls.contains("atrim=start=5.000:end=8.000"));
    assert!(calls.contains("concat=n=2:v=1:a=2[video][audio0][audio1]"));
}

#[test]
fn splits_in_time_order_and_replays() {
    let mut scratch = Scratch::new();
    let reply = scratch.replay(|s| Request::Split {
        input: s.input(),
        output: "piece.mp4".into(),
        points_ms: vec![6000, 2500],
    });
    assert_eq!(
        reply.files,
        [
            scratch.file("output/piece-1.mp4"),
            scratch.file("output/piece-2.mp4"),
            scratch.file("output/piece-3.mp4"),
        ]
    );
    let calls = scratch.calls();
    for expected in [
        "-t\n2.500",
        "-ss\n2.500",
        "-t\n3.500",
        "-ss\n6.000",
        "-t\n4.125",
    ] {
        assert!(calls.contains(expected), "{calls}");
    }
}

#[test]
fn does_not_publish_partial_split_when_a_tool_fails() {
    let mut scratch = Scratch::new();
    scratch.tool(
        "ffmpeg",
        &format!(
            r#"{ENCODE}
case "$target" in *piece-2*) printf 'cannot encode\n' >&2; exit 23;; esac"#
        ),
    );
    fs::create_dir(scratch.file("output")).unwrap();
    fs::write(scratch.file("output/piece-1.mp4"), b"existing").unwrap();
    let request = || Request::Split {
        input: scratch.input(),
        output: "piece.mp4".into(),
        points_ms: vec![2000],
    };
    assert!(
        matches!(scratch.call(request()), Err(Error::Tool { name: "ffmpeg", message }) if message.contains("cannot encode"))
    );
    assert_eq!(
        fs::read(scratch.file("output/piece-1.mp4")).unwrap(),
        b"existing"
    );
    assert_eq!(fs::read_dir(scratch.file("output")).unwrap().count(), 1);
    assert!(!scratch.file("jobs").join(jobs::key("job-1")).exists());
}

#[test]
fn rejects_empty_tool_output_and_reports_probe_failures() {
    let mut scratch = Scratch::new();
    scratch.tool("ffprobe", "exit 23");
    assert!(matches!(
        scratch.call(scratch.convert("out.gif")),
        Err(Error::Tool {
            name: "ffprobe",
            ..
        })
    ));
    scratch.tool("ffprobe", "printf malformed");
    assert!(matches!(
        scratch.call(scratch.convert("out.gif")),
        Err(Error::InvalidProbe(_))
    ));
    scratch.tool("ffprobe", PROBE);
    scratch.tool("ffmpeg", "exit 0");
    assert!(matches!(
        scratch.call(scratch.convert("out.gif")),
        Err(Error::Tool { name: "ffmpeg", .. })
    ));
    assert_eq!(fs::read_dir(scratch.file("output")).unwrap().count(), 0);
}

#[test]
fn rejects_bad_requests_and_protects_the_source() {
    let mut scratch = Scratch::new();
    let input = scratch.input();
    for request in [
        scratch.convert("../escape.mp4"),
        scratch.convert("image-%03d.png"),
        scratch.convert("no-extension"),
        scratch.convert("playlist.m3u8"),
        Request::Convert {
            input: input.clone(),
            output: "out.mp4".into(),
            options: ConvertOptions {
                size: Some((0, 10)),
                ..Default::default()
            },
        },
        Request::Convert {
            input: input.clone(),
            output: "out.mp4".into(),
            options: ConvertOptions {
                volume_db: Some(f64::NAN),
                ..Default::default()
            },
        },
        Request::Convert {
            input: input.clone(),
            output: "out.mp4".into(),
            options: ConvertOptions {
                clip: Some(TimeRange {
                    start_ms: 12,
                    end_ms: 12,
                }),
                ..Default::default()
            },
        },
        Request::Split {
            input: input.clone(),
            output: "out.mp4".into(),
            points_ms: vec![10125],
        },
        Request::RemoveRanges {
            input: input.clone(),
            output: "out.mp4".into(),
            ranges: vec![TimeRange {
                start_ms: 0,
                end_ms: 10125,
            }],
        },
    ] {
        assert!(matches!(
            scratch.call(request),
            Err(Error::InvalidRequest(_))
        ));
    }
    scratch.0.settings.insert("folder".into(), ".".into());
    assert!(matches!(
        scratch.call(scratch.convert("input.mkv")),
        Err(Error::Conflict(_))
    ));
    assert_eq!(fs::read(input).unwrap(), b"source");
    assert!(!scratch.file("calls").exists());
}

#[test]
fn reports_missing_input_and_honors_stop_before_starting_a_tool() {
    let mut scratch = Scratch::new();
    fs::remove_file(scratch.input()).unwrap();
    assert!(
        matches!(scratch.call(scratch.convert("out.gif")), Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound)
    );
    scratch.0.stop_after_emits = Some(0);
    assert!(matches!(
        scratch.call(scratch.convert("out.gif")),
        Err(Error::Stopped)
    ));
    assert!(!scratch.file("calls").exists());
}

#[test]
fn rejects_invalid_settings() {
    let mut scratch = Scratch::new();
    for (name, value) in [
        ("ffmpeg", ""),
        ("ffprobe", "\0"),
        ("folder", ""),
        ("job_memory_days", "18446744073709551615"),
    ] {
        let old = scratch.0.settings.insert(name.into(), value.into());
        assert!(
            matches!(scratch.call(scratch.convert("out.gif")), Err(Error::InvalidSetting { name: bad, .. }) if bad == name)
        );
        if let Some(old) = old {
            scratch.0.settings.insert(name.into(), old);
        } else {
            scratch.0.settings.remove(name);
        }
    }
}

#[test]
fn stops_quickly_while_another_holder_has_the_lock() {
    let mut scratch = Scratch::new();
    let jobs = scratch.file("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let held = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(jobs.join(".lock"))
        .unwrap();
    held.lock().unwrap();
    scratch.0.stop_after_emits = Some(0);
    let start = std::time::Instant::now();
    assert!(matches!(
        scratch.call(scratch.convert("out.gif")),
        Err(Error::Stopped)
    ));
    assert!(start.elapsed() < Duration::from_secs(2));
    drop(held);
}

#[test]
fn prunes_old_temps_and_replies_in_the_configured_folder() {
    let mut scratch = Scratch::new();
    let folder = scratch.file("elsewhere");
    fs::create_dir(&folder).unwrap();
    scratch
        .0
        .settings
        .insert("folder".into(), folder.to_str().unwrap().into());
    scratch
        .0
        .settings
        .insert("job_memory_days".into(), "1".into());
    scratch.0.job_id = "../old".into();
    let reply = scratch.call(scratch.convert("out.gif")).unwrap();
    assert_eq!(reply.files, [folder.join("out.gif")]);
    let jobs = scratch.file("jobs");
    let record = jobs.join(jobs::key("../old"));
    age(&record, 86_401);
    for dir in [&folder, &jobs, &scratch.0.data_dir] {
        for name in [".media.tmp-old", ".media.tmp-young", "ordinary"] {
            fs::write(dir.join(name), "").unwrap();
            if name != ".media.tmp-young" {
                age(&dir.join(name), 3601);
            }
        }
    }
    scratch.0.job_id = "new".into();
    scratch.call(scratch.convert("out.gif")).unwrap();
    assert!(!record.exists());
    assert!(jobs.join(jobs::key("new")).exists());
    for dir in [&folder, &jobs, &scratch.0.data_dir] {
        assert!(!dir.join(".media.tmp-old").exists());
        assert!(dir.join(".media.tmp-young").exists());
        assert!(dir.join("ordinary").exists());
    }
    assert_eq!(
        scratch
            .0
            .logs
            .iter()
            .filter(|line| line.message.contains("Removed old temp file"))
            .count(),
        3
    );
}

fn failed_journals(jobs: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(jobs)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with(".pending.failed-")
        })
        .collect();
    paths.sort();
    paths
}

#[test]
fn quarantines_a_damaged_pending_journal_and_carries_on() {
    let mut scratch = Scratch::new();
    let jobs = scratch.file("jobs");
    fs::create_dir_all(&jobs).unwrap();

    fs::write(jobs.join(".pending"), b"not a journal").unwrap();
    scratch.0.job_id = "first".into();
    scratch.call(scratch.convert("first.mp4")).unwrap();
    assert!(!jobs.join(".pending").exists());
    let failed = failed_journals(&jobs);
    assert_eq!(failed.len(), 1);
    assert_eq!(fs::read(&failed[0]).unwrap(), b"not a journal");
    assert!(scratch.0.logs.iter().any(|line| line.level == Level::Red));

    fs::write(jobs.join(".pending"), b"broken again").unwrap();
    scratch.0.job_id = "second".into();
    scratch.call(scratch.convert("second.mp4")).unwrap();
    let failed = failed_journals(&jobs);
    assert_eq!(failed.len(), 2);
    assert_ne!(failed[0], failed[1]);
    assert!(
        failed
            .iter()
            .any(|path| fs::read(path).unwrap() == b"broken again")
    );
}

#[test]
fn keeps_pending_on_a_transient_error() {
    let mut scratch = Scratch::new();
    let jobs = scratch.file("jobs");
    fs::create_dir_all(&jobs).unwrap();
    fs::write(jobs.join(".pending"), b"not a journal").unwrap();
    let mut permissions = fs::metadata(&jobs).unwrap().permissions();
    permissions.set_mode(0o000);
    fs::set_permissions(&jobs, permissions).unwrap();
    if fs::read(jobs.join(".pending")).is_ok() {
        // Root ignores the mode; skip.
        let mut permissions = fs::metadata(&jobs).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&jobs, permissions).unwrap();
        return;
    }
    assert!(matches!(
        jobs::recover(&jobs, &mut scratch.0),
        Err(Error::Io(_))
    ));
    let mut permissions = fs::metadata(&jobs).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&jobs, permissions).unwrap();
    assert_eq!(fs::read(jobs.join(".pending")).unwrap(), b"not a journal");
}

#[test]
fn keeps_a_temp_file_named_by_a_failed_journal() {
    let mut scratch = Scratch::new();
    let jobs = scratch.file("jobs");
    let folder = scratch.file("output");
    fs::create_dir_all(&jobs).unwrap();
    fs::create_dir_all(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    let kept = folder.join(".kept.mp4.tmp-1-0");
    let dropped = folder.join(".dropped.mp4.tmp-1-0");
    for path in [&kept, &dropped] {
        fs::write(path, "staged").unwrap();
        age(path, 3_601);
    }
    let record = serde_json::json!({ "files": [{ "temp": kept.clone() }] });
    fs::write(
        jobs.join(".pending.failed-1"),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();

    scratch.call(scratch.convert("out.mp4")).unwrap();
    assert!(kept.is_file());
    assert!(!dropped.exists());
}

#[test]
fn reports_a_corrupt_reply_without_converting_again() {
    let mut scratch = Scratch::new();
    scratch.call(scratch.convert("out.gif")).unwrap();
    let calls = scratch.calls();
    fs::write(scratch.file("jobs").join(jobs::key("job-1")), b"{").unwrap();
    assert!(matches!(
        scratch.call(scratch.convert("out.gif")),
        Err(Error::InvalidRecord(_))
    ));
    assert_eq!(scratch.calls(), calls);
}
