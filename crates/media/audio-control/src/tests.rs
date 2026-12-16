use super::*;
use au_core::{Level, TestCtx};
use serde_json::json;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

static SCRIPT_ACCESS: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("au-audio-control-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => {
                    let mut scratch = Self(TestCtx::new(path));
                    scratch.fake_tools();
                    return scratch;
                }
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

    fn fake_tools(&mut self) {
        self.tool("pw_dump", "cat dump.json");
        self.tool(
            "wpctl",
            r#"
            echo "$*" >> calls
            case "$1" in
                get-volume) cat "volume-$2" ;;
                set-volume) echo "$3" > volume-set ;;
                set-mute) echo "$3" > mute-set ;;
                set-default) echo "$2" > default-set ;;
                *) exit 27 ;;
            esac
        "#,
        );
    }

    fn dump(&self, objects: serde_json::Value) {
        fs::write(self.file("dump.json"), objects.to_string()).unwrap();
    }

    fn standard(&self) {
        self.dump(standard_dump());
        fs::write(self.file("volume-69"), "Volume: 0.40\n").unwrap();
        fs::write(self.file("volume-72"), "Volume: 0.55 [MUTED]\n").unwrap();
    }

    fn run(&mut self, request: Request) -> Result<Response, Error> {
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        run(request, &mut self.0)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.data_dir.join(name)
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.file("calls")).unwrap_or_default()
    }

    fn infos(&self) -> usize {
        self.0
            .logs
            .iter()
            .filter(|line| line.level == Level::Info)
            .count()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
}

fn node(id: u32, name: &str, class: &str, description: &str) -> serde_json::Value {
    json!({
        "id": id,
        "type": "PipeWire:Interface:Node",
        "info": {"props": {"media.class": class, "node.name": name, "node.description": description}}
    })
}

fn standard_dump() -> serde_json::Value {
    json!([
        {"id": 30, "type": "PipeWire:Interface:Node", "info": {"props": {"node.name": "Dummy-Driver"}}},
        node(68, "out.hdmi", "Audio/Sink", "HDMI Monitor"),
        node(69, "out.speakers", "Audio/Sink", "Desk Speakers"),
        node(70, "out.headphones", "Audio/Sink", "Front Headphones"),
        node(71, "in.line", "Audio/Source", "Line Input"),
        node(72, "in.mic", "Audio/Source", "Desk Microphone"),
        {"id": 134, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Stream/Output/Audio", "node.name": "player"}}},
        {"id": 37, "type": "PipeWire:Interface:Metadata", "props": {"metadata.name": "sm-settings"},
         "metadata": [{"key": "default.audio.sink", "value": {"name": "ignored"}}]},
        {"id": 40, "type": "PipeWire:Interface:Metadata", "props": {"metadata.name": "default"},
         "metadata": [
            {"key": "default.configured.audio.sink", "value": {"name": "out.hdmi"}},
            {"key": "default.audio.sink", "value": {"name": "out.speakers"}},
            {"key": "default.audio.source", "value": {"name": "in.mic"}}
         ]}
    ])
}

fn device(id: u32, name: &str, description: &str) -> Device {
    Device {
        id,
        name: name.into(),
        description: description.into(),
    }
}

fn standard_state() -> State {
    State {
        output: Some(Active {
            device: device(69, "out.speakers", "Desk Speakers"),
            volume_percent: 40,
            muted: false,
        }),
        input: Some(Active {
            device: device(72, "in.mic", "Desk Microphone"),
            volume_percent: 55,
            muted: true,
        }),
        outputs: vec![
            device(68, "out.hdmi", "HDMI Monitor"),
            device(69, "out.speakers", "Desk Speakers"),
            device(70, "out.headphones", "Front Headphones"),
        ],
        inputs: vec![
            device(71, "in.line", "Line Input"),
            device(72, "in.mic", "Desk Microphone"),
        ],
    }
}

fn output(device: &str) -> Request {
    Request::Output {
        device: device.into(),
    }
}

fn input(device: &str) -> Request {
    Request::Input {
        device: device.into(),
    }
}

fn old(path: PathBuf, age: Duration) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - age)
        .unwrap();
}

#[test]
fn state_reports_active_devices_fresh_and_never_from_a_record() {
    let mut scratch = Scratch::new();
    scratch.standard();
    assert_eq!(
        scratch.run(Request::State).unwrap(),
        Response::State(standard_state())
    );
    assert!(scratch.0.progress_calls > 0);
    fs::write(scratch.file("volume-69"), "Volume: 0.07\n").unwrap();
    let Response::State(state) = scratch.run(Request::State).unwrap() else {
        panic!("not a state");
    };
    assert_eq!(state.output.unwrap().volume_percent, 7);
    let records = fs::read_dir(scratch.file("jobs")).unwrap().filter(|entry| {
        entry
            .as_ref()
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("job-")
    });
    assert_eq!(records.count(), 0);
    assert!(scratch.0.emitted.is_empty());
}

#[test]
fn state_without_defaults_has_no_active_device_and_reads_no_volume() {
    let mut scratch = Scratch::new();
    scratch.dump(json!([
        node(68, "out.hdmi", "Audio/Sink", "HDMI Monitor"),
        {"id": 40, "type": "PipeWire:Interface:Metadata", "props": {"metadata.name": "default"}, "metadata": []}
    ]));
    let Response::State(state) = scratch.run(Request::State).unwrap() else {
        panic!("not a state");
    };
    assert_eq!((state.output, state.input), (None, None));
    assert_eq!(state.outputs, vec![device(68, "out.hdmi", "HDMI Monitor")]);
    assert!(state.inputs.is_empty());
    assert_eq!(scratch.calls(), "");
}

#[test]
fn state_uses_nick_then_name_when_there_is_no_description() {
    let mut scratch = Scratch::new();
    scratch.dump(json!([
        {"id": 1, "type": "PipeWire:Interface:Node",
         "info": {"props": {"media.class": "Audio/Sink", "node.name": "a", "node.nick": "Nick"}}},
        {"id": 2, "type": "PipeWire:Interface:Node",
         "info": {"props": {"media.class": "Audio/Sink", "node.name": "b"}}}
    ]));
    let Response::State(state) = scratch.run(Request::State).unwrap() else {
        panic!("not a state");
    };
    assert_eq!(
        state.outputs,
        vec![device(1, "a", "Nick"), device(2, "b", "b")]
    );
}

#[test]
fn sets_volume_once_per_job() {
    let mut scratch = Scratch::new();
    scratch.0.job_id = "../volume".into();
    let reply = scratch.run(Request::Volume { percent: 45 }).unwrap();
    assert_eq!(reply, Response::Volume { percent: 45 });
    assert_eq!(scratch.calls(), "set-volume @DEFAULT_AUDIO_SINK@ 45%\n");
    assert_eq!(
        fs::read_to_string(scratch.file("volume-set")).unwrap(),
        "45%\n"
    );

    fs::write(scratch.file("volume-set"), "external").unwrap();
    let again = scratch.run(Request::Volume { percent: 80 }).unwrap();
    assert_eq!(again, reply);
    assert_eq!(scratch.calls(), "set-volume @DEFAULT_AUDIO_SINK@ 45%\n");
    assert_eq!(fs::read(scratch.file("volume-set")).unwrap(), b"external");

    scratch.0.job_id = "other".into();
    scratch.run(Request::Volume { percent: 0 }).unwrap();
    assert!(
        scratch
            .calls()
            .ends_with("set-volume @DEFAULT_AUDIO_SINK@ 0%\n")
    );
    assert!(scratch.0.progress_calls > 0);
}

#[test]
fn volume_above_100_is_refused_before_any_tool_runs() {
    let mut scratch = Scratch::new();
    assert!(matches!(
        scratch.run(Request::Volume { percent: 101 }),
        Err(Error::InvalidVolume {
            percent: 101,
            max: 100
        })
    ));
    assert_eq!(scratch.calls(), "");
    scratch.run(Request::Volume { percent: 100 }).unwrap();
}

#[test]
fn volume_boost_is_opt_in_and_capped_at_150() {
    let mut scratch = Scratch::new();
    for (value, max) in [("false", 100), ("true", 150)] {
        scratch
            .0
            .settings
            .insert("allow_volume_boost".into(), value.into());
        assert!(matches!(
            scratch.run(Request::Volume { percent: max + 1 }),
            Err(Error::InvalidVolume { max: limit, .. }) if limit == max
        ));
    }
    assert_eq!(scratch.calls(), "");
    assert_eq!(
        scratch.run(Request::Volume { percent: 150 }).unwrap(),
        Response::Volume { percent: 150 }
    );
    assert_eq!(scratch.calls(), "set-volume @DEFAULT_AUDIO_SINK@ 150%\n");
}

#[test]
fn mutes_and_unmutes_the_mic_once_per_job() {
    let mut scratch = Scratch::new();
    scratch.0.job_id = "mic-on".into();
    for muted in [true, false] {
        assert_eq!(
            scratch.run(Request::MicMute { muted }).unwrap(),
            Response::MicMute { muted: true }
        );
    }
    scratch.0.job_id = "mic-off".into();
    assert_eq!(
        scratch.run(Request::MicMute { muted: false }).unwrap(),
        Response::MicMute { muted: false }
    );
    assert_eq!(
        scratch.calls(),
        "set-mute @DEFAULT_AUDIO_SOURCE@ 1\nset-mute @DEFAULT_AUDIO_SOURCE@ 0\n"
    );
}

#[test]
fn mutes_and_unmutes_once_per_job() {
    let mut scratch = Scratch::new();
    scratch.0.job_id = "mute-1".into();
    assert_eq!(
        scratch.run(Request::Mute { muted: true }).unwrap(),
        Response::Mute { muted: true }
    );
    assert_eq!(fs::read_to_string(scratch.file("mute-set")).unwrap(), "1\n");
    assert_eq!(
        scratch.run(Request::Mute { muted: false }).unwrap(),
        Response::Mute { muted: true }
    );
    assert_eq!(scratch.calls(), "set-mute @DEFAULT_AUDIO_SINK@ 1\n");
    scratch.0.job_id = "mute-2".into();
    assert_eq!(
        scratch.run(Request::Mute { muted: false }).unwrap(),
        Response::Mute { muted: false }
    );
    assert_eq!(fs::read_to_string(scratch.file("mute-set")).unwrap(), "0\n");
}

#[test]
fn switches_output_by_id_name_or_description_once_per_job() {
    let mut scratch = Scratch::new();
    scratch.standard();
    let headphones = device(70, "out.headphones", "Front Headphones");
    for (job, query, expected) in [
        ("a", "68", device(68, "out.hdmi", "HDMI Monitor")),
        (
            "b",
            "out.speakers",
            device(69, "out.speakers", "Desk Speakers"),
        ),
        ("c", "headphones", headphones.clone()),
        ("d", "  FRONT head ", headphones.clone()),
    ] {
        scratch.0.job_id = job.into();
        assert_eq!(
            scratch.run(output(query)).unwrap(),
            Response::Output(expected.clone())
        );
        let set = fs::read_to_string(scratch.file("default-set")).unwrap();
        assert_eq!(set.trim(), expected.id.to_string());
    }
    fs::write(scratch.file("default-set"), "external").unwrap();
    assert_eq!(
        scratch.run(output("hdmi")).unwrap(),
        Response::Output(headphones)
    );
    assert_eq!(fs::read(scratch.file("default-set")).unwrap(), b"external");
}

#[test]
fn switches_input_and_never_matches_an_output() {
    let mut scratch = Scratch::new();
    scratch.standard();
    assert_eq!(
        scratch.run(input("line")).unwrap(),
        Response::Input(device(71, "in.line", "Line Input"))
    );
    assert_eq!(scratch.calls(), "set-default 71\n");
    scratch.0.job_id = "second".into();
    assert!(matches!(
        scratch.run(input("headphones")),
        Err(Error::NoDevice(_))
    ));
    assert!(matches!(scratch.run(input("70")), Err(Error::NoDevice(_))));
    assert!(matches!(
        scratch.run(output("line")),
        Err(Error::NoDevice(_))
    ));
    assert_eq!(scratch.calls(), "set-default 71\n");
}

#[test]
fn a_failed_switch_leaves_no_record_so_the_job_can_run_again() {
    let mut scratch = Scratch::new();
    scratch.standard();
    assert!(matches!(
        scratch.run(output("nothing")),
        Err(Error::NoDevice(_))
    ));
    assert_eq!(
        scratch.run(output("hdmi")).unwrap(),
        Response::Output(device(68, "out.hdmi", "HDMI Monitor"))
    );
}

#[test]
fn ambiguous_device_lists_every_match() {
    let mut scratch = Scratch::new();
    scratch.standard();
    match scratch.run(output("out.")) {
        Err(Error::AmbiguousDevice { query, matches }) => {
            assert_eq!(query, "out.");
            assert_eq!(matches, ["out.hdmi", "out.speakers", "out.headphones"]);
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(scratch.run(output("  ")), Err(Error::NoDevice(_))));
    assert_eq!(scratch.calls(), "");
}

#[test]
fn bad_settings_are_errors() {
    for (name, value) in [
        ("job_memory_days", "soon"),
        ("job_memory_days", "-1"),
        ("job_memory_days", "18446744073709551615"),
        ("wpctl", ""),
        ("pw_dump", "a\0b"),
    ] {
        let mut scratch = Scratch::new();
        scratch.0.settings.insert(name.into(), value.into());
        assert!(
            matches!(
                scratch.run(Request::State),
                Err(Error::InvalidSetting { name: bad, .. }) if bad == name
            ),
            "{name}={value:?}"
        );
        assert_eq!(scratch.calls(), "");
    }
}

#[test]
fn missing_and_failing_tools_are_errors() {
    let mut scratch = Scratch::new();
    scratch.standard();
    let missing = scratch.file("nope").to_str().unwrap().to_owned();
    scratch.0.settings.insert("pw_dump".into(), missing.clone());
    assert!(matches!(
        scratch.run(Request::State),
        Err(Error::ToolMissing { tool, .. }) if tool == missing
    ));
    scratch.0.settings.insert("wpctl".into(), missing);
    assert!(matches!(
        scratch.run(Request::Mute { muted: true }),
        Err(Error::ToolMissing { .. })
    ));

    let mut scratch = Scratch::new();
    scratch.tool("wpctl", "exit 3");
    let error = scratch.run(Request::Volume { percent: 5 }).unwrap_err();
    assert!(matches!(error, Error::ToolFailed { .. }), "{error}");
    scratch.tool("pw_dump", "echo '[]'; exit 1");
    assert!(matches!(
        scratch.run(Request::State),
        Err(Error::ToolFailed { .. })
    ));
}

#[test]
fn unreadable_tool_output_is_an_error() {
    let mut scratch = Scratch::new();
    scratch.standard();
    for text in ["not json", "{}", "[1, 2"] {
        fs::write(scratch.file("dump.json"), text).unwrap();
        assert!(
            matches!(scratch.run(Request::State), Err(Error::BadOutput { .. })),
            "{text}"
        );
    }
    scratch.dump(json!([{
        "id": 4294967296u64, "type": "PipeWire:Interface:Node",
        "info": {"props": {"media.class": "Audio/Sink", "node.name": "big"}}
    }]));
    assert!(matches!(
        scratch.run(Request::State),
        Err(Error::BadOutput { .. })
    ));

    scratch.standard();
    for text in [
        "",
        "Volume: loud\n",
        "Level: 0.5\n",
        "Volume: -1\n",
        "Volume: NaN\n",
    ] {
        fs::write(scratch.file("volume-69"), text).unwrap();
        assert!(
            matches!(scratch.run(Request::State), Err(Error::BadOutput { .. })),
            "{text:?}"
        );
    }
}

#[test]
fn a_stored_record_that_cannot_be_read_is_an_error() {
    let mut scratch = Scratch::new();
    scratch.0.job_id = "x".into();
    scratch.run(Request::Mute { muted: true }).unwrap();
    let record = fs::read_dir(scratch.file("jobs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("job-")
        })
        .unwrap();
    fs::write(record, "garbage").unwrap();
    assert!(matches!(
        scratch.run(Request::Mute { muted: true }),
        Err(Error::InvalidRecord)
    ));
    assert_eq!(scratch.calls().lines().count(), 1);
}

#[test]
fn a_stopping_crate_does_nothing() {
    let mut scratch = Scratch::new();
    scratch.standard();
    scratch.0.stop_after_emits = Some(0);
    for request in [
        Request::State,
        Request::Volume { percent: 10 },
        Request::Mute { muted: true },
        output("hdmi"),
        input("line"),
    ] {
        assert!(matches!(scratch.run(request), Err(Error::Stopped)));
    }
    assert_eq!(scratch.calls(), "");
}

#[test]
fn stops_quickly_while_another_holder_has_the_lock() {
    let mut scratch = Scratch::new();
    let jobs = scratch.file("jobs");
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
    assert!(matches!(
        scratch.run(Request::Mute { muted: true }),
        Err(Error::Stopped)
    ));
    assert!(start.elapsed() < Duration::from_secs(2));
    drop(held);
}

#[test]
fn removes_temp_files_older_than_an_hour_and_logs_one_line_each() {
    let mut scratch = Scratch::new();
    scratch.run(Request::Mute { muted: true }).unwrap();
    let data_temp = scratch.file(".state.tmp-9");
    let jobs_temp = scratch.file("jobs/.job-00.tmp-1-2");
    let fresh = scratch.file("jobs/.job-01.tmp-1-3");
    let other = scratch.file("keep.txt");
    for path in [&data_temp, &jobs_temp, &fresh, &other] {
        fs::write(path, "x").unwrap();
    }
    old(data_temp.clone(), Duration::from_secs(3_601));
    old(jobs_temp.clone(), Duration::from_secs(7_200));
    old(other.clone(), Duration::from_secs(86_400 * 30));
    let before = scratch.infos();
    scratch.run(Request::State).unwrap_err();
    assert!(!data_temp.exists() && !jobs_temp.exists());
    assert!(fresh.exists() && other.exists());
    assert_eq!(scratch.infos() - before, 2);
}

#[test]
fn forgets_job_records_after_job_memory_days() {
    let mut scratch = Scratch::new();
    scratch.0.job_id = "j".into();
    scratch.run(Request::Mute { muted: true }).unwrap();
    let record = fs::read_dir(scratch.file("jobs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("job-")
        })
        .unwrap();
    old(record.clone(), Duration::from_secs(86_400 * 6));
    scratch.run(Request::Mute { muted: false }).unwrap();
    assert!(record.exists());
    assert_eq!(scratch.calls().lines().count(), 1);

    scratch
        .0
        .settings
        .insert("job_memory_days".into(), "5".into());
    scratch.run(Request::Mute { muted: false }).unwrap();
    assert_eq!(scratch.calls().lines().count(), 2);
    assert_eq!(fs::read_to_string(scratch.file("mute-set")).unwrap(), "0\n");
}

#[test]
fn responses_and_requests_survive_json() {
    let reply = Response::State(standard_state());
    let json = serde_json::to_string(&reply).unwrap();
    assert_eq!(serde_json::from_str::<Response>(&json).unwrap(), reply);
    let request = output("x");
    let json = serde_json::to_string(&request).unwrap();
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), request);
}
