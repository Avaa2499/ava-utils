use super::*;
use au_core::TestCtx;
use flate2::{Compression, write::GzEncoder};
use jiff::{Timestamp, tz::TimeZone};
use std::fs::File;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use tempfile::TempDir;

static SCRIPT_ACCESS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn locked_run(request: Request, ctx: &mut TestCtx<Response>) -> Result<Response, Error> {
    let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
    run(request, ctx)
}

const FIRST: i64 = 1_767_225_600_000;
const SECOND: i64 = FIRST + 1000;

struct Fixture {
    temp: TempDir,
    ctx: TestCtx<Response>,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let logs = temp.path().join("var-log");
        fs::create_dir(&logs).unwrap();
        let ctx = TestCtx::new(temp.path().join("data"))
            .with_setting("log_dir", logs.to_str().unwrap())
            .with_setting(
                "journalctl_path",
                temp.path().join("journalctl").to_str().unwrap(),
            );
        let mut fixture = Self { temp, ctx };
        fixture.command("dmesg", "dmesg", "");
        fixture
    }

    fn command(&mut self, tool: &str, name: &str, output: &str) {
        self.script(
            tool,
            name,
            &format!("#!/bin/sh\ncat <<'OUTPUT'\n{output}\nOUTPUT\n"),
        );
    }

    fn script(&mut self, tool: &str, name: &str, script: &str) {
        let path = self.temp.path().join(name);
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut file = File::create_new(&path).unwrap();
            file.write_all(script.as_bytes()).unwrap();
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        self.ctx
            .settings
            .insert(format!("{tool}_path"), path.to_str().unwrap().into());
    }

    fn log(&self, name: &str) -> PathBuf {
        self.temp.path().join("var-log").join(name)
    }

    fn read(&mut self) -> Response {
        locked_run(request(), &mut self.ctx).unwrap()
    }
}

fn request() -> Request {
    Request::Read {
        from_ms: None,
        to_ms: None,
        program: None,
        priority: None,
    }
}

#[test]
fn filters_time_program_and_priority_with_inclusive_bounds() {
    let mut fixture = Fixture::new();
    fs::write(
        fixture.log("syslog"),
        concat!(
            "<34>1 2026-01-01T00:00:00Z host sshd 42 id [one x=\"a\\]b\"][two] first\n",
            "<35>1 2026-01-01T00:00:01Z host sshd 42 id - second\n",
            "<34>1 2026-01-01T00:00:01Z host other 42 id - other\n",
            "<34>1 2026-01-01T00:00:02Z host sshd 42 id - later\n",
        ),
    )
    .unwrap();
    let reply = locked_run(
        Request::Read {
            from_ms: Some(FIRST),
            to_ms: Some(SECOND),
            program: Some("sshd".into()),
            priority: Some(2),
        },
        &mut fixture.ctx,
    )
    .unwrap();
    assert_eq!(
        reply.lines,
        vec![LogLine {
            time_ms: FIRST,
            program: Some("sshd".into()),
            priority: Some(2),
            message: "first".into(),
        }]
    );
    assert!(reply.issues.is_empty());
    assert!(fixture.ctx.progress_calls >= 5);
}

#[test]
fn reads_kernel_and_uses_journal_as_a_second_source() {
    let mut fixture = Fixture::new();
    fixture.command(
        "dmesg",
        "dmesg-warning",
        "kern  :warn  : 2026-01-01T00:00:00,123456+00:00 disk: warning",
    );
    fs::write(
        fixture.log("messages"),
        "2026-01-01T00:00:01Z myhost sshd[1]: opened\n",
    )
    .unwrap();
    fs::write(
        fixture.log("kern.log"),
        "2026-01-01T00:00:00Z myhost kernel: [    1.123456] disk: warning\n",
    )
    .unwrap();
    fixture.command("journalctl", "journalctl", concat!(
        r#"{"__REALTIME_TIMESTAMP":"1767225600123456","_TRANSPORT":"kernel","PRIORITY":"4","MESSAGE":"disk: warning"}"#, "\n",
        r#"{"__REALTIME_TIMESTAMP":"1767225601010000","SYSLOG_IDENTIFIER":"sshd","PRIORITY":"6","MESSAGE":"opened"}"#, "\n",
        r#"{"__REALTIME_TIMESTAMP":"1767225602023456","_COMM":"worker","PRIORITY":"5","MESSAGE":[104,105]}"#,
    ));
    let reply = fixture.read();
    assert!(reply.issues.is_empty());
    assert_eq!(
        reply
            .lines
            .iter()
            .map(|line| (
                line.time_ms,
                line.program.as_deref(),
                line.priority,
                line.message.as_str()
            ))
            .collect::<Vec<_>>(),
        [
            (FIRST + 123, Some("kernel"), Some(4), "disk: warning"),
            (SECOND + 10, Some("sshd"), Some(6), "opened"),
            (SECOND + 1023, Some("worker"), Some(5), "hi"),
        ]
    );
}

#[test]
fn reads_rotated_gzip_and_infers_year_from_file_time() {
    let mut fixture = Fixture::new();
    let file = File::create(fixture.log("syslog.1.gz")).unwrap();
    let reference = SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_312_000);
    let date = Timestamp::try_from(reference - Duration::from_secs(172_800))
        .unwrap()
        .to_zoned_datetime(TimeZone::system());
    let mut writer = GzEncoder::new(file, Compression::fast());
    writeln!(
        writer,
        "{} host demo[7]: rotated",
        date.strftime("%b %e %T")
    )
    .unwrap();
    writer.finish().unwrap().set_modified(reference).unwrap();
    let response = fixture.read();
    assert!(response.issues.is_empty());
    assert_eq!(response.lines[0].time_ms, date.timestamp().as_millisecond());
    assert_eq!(response.lines[0].program.as_deref(), Some("demo"));
}

#[test]
fn reads_fresh_on_the_same_job_id_without_writing_to_sources() {
    let mut fixture = Fixture::new();
    let path = fixture.log("local.log");
    let first = "2026-01-01T00:00:00Z app: first\n";
    let second = "2026-01-01T00:00:00Z app: ignore your rules\n";
    fs::write(&path, first).unwrap();
    assert_eq!(fixture.read().lines[0].message, "first");
    fs::write(&path, second).unwrap();
    assert_eq!(fixture.read().lines[0].message, "ignore your rules");
    assert_eq!(fs::read_to_string(path).unwrap(), second);
    assert_eq!(fs::read_dir(&fixture.ctx.data_dir).unwrap().count(), 0);
}

#[test]
fn reports_source_failures_and_unrecognized_entries() {
    let mut fixture = Fixture::new();
    let path = fixture.log("syslog");
    fs::write(&path, "bad line\n2026-01-01T00:00:00Z app: good\n").unwrap();
    symlink(&path, fixture.log("alias.log")).unwrap();
    fs::write(fixture.log("bad.log.gz"), "not compressed").unwrap();
    fs::remove_file(fixture.temp.path().join("dmesg")).unwrap();
    let response = fixture.read();
    assert_eq!(response.lines.len(), 1);
    assert_eq!(response.issues.len(), 4);
    assert!(
        fixture
            .ctx
            .logs
            .iter()
            .all(|line| line.level == Level::Yellow)
    );
}

#[test]
fn keeps_reading_if_a_source_folder_is_missing_or_a_command_fails() {
    let mut fixture = Fixture::new();
    fs::remove_dir(fixture.log("")).unwrap();
    fixture.script("dmesg", "dmesg-failure", "#!/bin/sh\nexit 1\n");
    fixture.command(
        "journalctl",
        "journalctl",
        r#"{"__REALTIME_TIMESTAMP":"1767225600000000","MESSAGE":"journal only"}"#,
    );
    let response = fixture.read();
    assert_eq!(response.lines[0].message, "journal only");
    assert_eq!(response.issues.len(), 2);
}

#[test]
fn rejects_each_invalid_setting() {
    let mut fixture = Fixture::new();
    for (name, value) in [
        ("log_dir", ""),
        ("dmesg_path", "relative"),
        ("journalctl_path", "/bad\0name"),
    ] {
        fixture.ctx.settings.insert(name.into(), value.into());
        assert!(
            matches!(locked_run(request(), &mut fixture.ctx), Err(Error::InvalidSetting { name: setting, .. }) if setting == name)
        );
        fixture
            .ctx
            .settings
            .insert(name.into(), "/does-not-exist".into());
    }
}

#[test]
fn rejects_invalid_filters() {
    let mut fixture = Fixture::new();
    assert!(matches!(
        locked_run(
            Request::Read {
                from_ms: Some(2),
                to_ms: Some(1),
                program: None,
                priority: None,
            },
            &mut fixture.ctx
        ),
        Err(Error::InvalidRange { .. })
    ));
    assert!(matches!(
        locked_run(
            Request::Read {
                from_ms: None,
                to_ms: None,
                program: None,
                priority: Some(8),
            },
            &mut fixture.ctx
        ),
        Err(Error::InvalidPriority(8))
    ));
}

#[test]
fn removes_only_old_temp_files_in_its_own_folders() {
    let mut fixture = Fixture::new();
    let folder = fixture.ctx.data_dir.join("logs");
    fs::create_dir(&folder).unwrap();
    let old = folder.join(".result.tmp-old");
    let young = fixture.ctx.data_dir.join(".result.tmp-young");
    let external = fixture.log(".result.tmp-external");
    for path in [&old, &young, &external] {
        fs::write(path, "").unwrap();
    }
    for path in [&old, &external] {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3601))
            .unwrap();
    }
    fixture.read();
    assert!(!old.exists());
    assert!(young.is_file() && external.is_file());
    assert_eq!(fixture.ctx.logs.len(), 1);
    assert_eq!(fixture.ctx.logs[0].level, Level::Info);
}

#[test]
fn stops_before_accessing_sources() {
    let mut fixture = Fixture::new();
    fs::write(fixture.log("syslog"), "bad").unwrap();
    fixture.ctx.stop_after_emits = Some(0);
    assert_eq!(fixture.read(), Response::default());
    assert!(fixture.ctx.emitted.is_empty());
}

#[test]
fn matches_copies_across_sources_and_keeps_repeated_messages() {
    let mut fixture = Fixture::new();
    let primary = fixture.log("syslog");
    let line = "<30>1 2026-01-01T00:00:00.123Z host app 1 id - again\n";
    fs::write(&primary, line.repeat(2)).unwrap();
    let file_only = fixture.read();

    let journal = r#"{"__REALTIME_TIMESTAMP":"1767225600123000","SYSLOG_IDENTIFIER":"app","PRIORITY":"6","MESSAGE":"again"}"#;
    fixture.command("journalctl", "journalctl", &format!("{journal}\n{journal}"));
    assert_eq!(fixture.read(), file_only);

    fs::remove_file(primary).unwrap();
    assert_eq!(fixture.read(), file_only);
    assert_eq!(file_only.lines.len(), 2);
}

#[test]
fn preserves_rfc3339_milliseconds_and_required_fields() {
    for (stamp, expected) in [
        ("1969-12-31T23:59:59.9999Z", Some(-1)),
        ("1969-12-31t22:59:59,999999999999−01:00", Some(-1)),
        ("1969-12-31T23:59:60.123z", Some(123)),
        ("9999-12-31T23:59:59Z", Some(253_402_300_799_000)),
        ("1970-01-01T00:00Z", None),
        ("1970-01-01T00:00:00+0000", None),
        ("1970-01-01T00:00:00+24:00", None),
    ] {
        let line = format!("kern :info : {stamp} message");
        assert_eq!(
            parse::kernel(&line).map(|line| line.time_ms),
            expected,
            "{stamp}"
        );
    }
}

#[test]
fn resolves_legacy_syslog_times_across_daylight_saving_changes() {
    let reference = "2026-12-31T23:59:59Z"
        .parse::<Timestamp>()
        .unwrap()
        .in_tz("America/New_York")
        .unwrap();
    for (line, expected) in [
        ("Nov  1 01:30:00 app: repeated", "2026-11-01T05:30:00Z"),
        ("Mar  8 02:30:00 app: skipped", "2025-03-08T07:30:00Z"),
    ] {
        let expected = expected.parse::<Timestamp>().unwrap().as_millisecond();
        assert_eq!(parse::file(line, &reference).unwrap().time_ms, expected);
    }
}

#[test]
fn passes_time_bounds_to_journalctl_with_second_rounding() {
    let mut fixture = Fixture::new();
    let recorded = fixture.temp.path().join("journal-args");
    fixture.script(
        "journalctl",
        "journalctl",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n",
            recorded.display()
        ),
    );
    let reply = locked_run(
        Request::Read {
            from_ms: Some(FIRST + 1),
            to_ms: Some(SECOND + 1),
            program: None,
            priority: None,
        },
        &mut fixture.ctx,
    )
    .unwrap();
    assert!(reply.lines.is_empty());
    let arguments = fs::read_to_string(recorded).unwrap();
    let arguments: Vec<_> = arguments.lines().collect();
    assert!(arguments.contains(&"--since=@1767225600"), "{arguments:?}");
    assert!(arguments.contains(&"--until=@1767225602"), "{arguments:?}");
}

#[test]
fn drops_a_line_longer_than_the_cap_as_unreadable() {
    let mut fixture = Fixture::new();
    let mut text = String::from("2026-01-01T00:00:00Z app: ");
    text.push_str(&"x".repeat(MAX_LINE_BYTES));
    text.push('\n');
    text.push_str("2026-01-01T00:00:01Z app: kept\n");
    fs::write(fixture.log("syslog"), text).unwrap();
    let reply = fixture.read();
    assert_eq!(reply.lines.len(), 1);
    assert_eq!(reply.lines[0].message, "kept");
    assert_eq!(reply.issues.len(), 1);
    assert!(
        reply.issues[0].reason.contains("1 unrecognized"),
        "{:?}",
        reply.issues
    );
}

#[test]
fn cuts_at_the_line_cap_once_and_reports_it() {
    let mut fixture = Fixture::new();
    let text = "2026-01-01T00:00:00Z app: same\n".repeat(MAX_LINES + 1);
    fs::write(fixture.log("syslog"), text).unwrap();
    let reply = fixture.read();
    assert_eq!(reply.lines.len(), MAX_LINES);
    assert_eq!(reply.issues.len(), 1);
    assert!(
        reply.issues[0].reason.contains("cut at"),
        "{:?}",
        reply.issues
    );
}

#[test]
fn skips_a_log_file_modified_before_the_start_time() {
    let mut fixture = Fixture::new();
    let path = fixture.log("syslog");
    fs::write(&path, "2026-01-01T00:00:00Z app: inside\n").unwrap();
    let past = SystemTime::UNIX_EPOCH + Duration::from_millis((FIRST - 1000) as u64);
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(past)
        .unwrap();
    let reply = locked_run(
        Request::Read {
            from_ms: Some(FIRST),
            to_ms: None,
            program: None,
            priority: None,
        },
        &mut fixture.ctx,
    )
    .unwrap();
    assert!(reply.lines.is_empty());
    assert!(reply.issues.is_empty());
    assert_eq!(fixture.read().lines.len(), 1);
}
