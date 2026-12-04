use super::*;
use au_core::TestCtx;
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;
use std::time::SystemTime;
use tempfile::TempDir;

static SCRIPT_ACCESS: Mutex<()> = Mutex::new(());

struct Fixture {
    dir: TempDir,
    ctx: TestCtx<Response>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let ctx = TestCtx::new(dir.path().join("data"));
        Self { dir, ctx }
    }

    fn tool(&mut self, body: &str) {
        let _lock = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.dir.path().join("exiftool");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        self.ctx
            .settings
            .insert("exiftool_path".into(), path.to_str().unwrap().into());
    }

    fn file(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        fs::write(&path, b"fake header").unwrap();
        path
    }

    fn probe(&mut self, paths: Vec<PathBuf>, only_problems: bool) -> Result<Response, Error> {
        let _lock = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        run(
            Request::Probe {
                paths,
                only_problems,
            },
            &mut self.ctx,
        )
    }
}

const JPEG: &str = r#"test "$1" = "-config" && test -z "$2" && test "$3" = "-fast" || exit 2
printf '%s\n' '[{"SourceFile":"ignored","File:FileType":"JPEG","File:FileTypeExtension":"JPG","File:MIMEType":"image/jpeg","File:ImageWidth":640,"IFD0:Model":"Camera","Composite:GPSLatitude":-10.5,"Composite:SubSecDateTimeOriginal":"2026:01:01 01:00:00.123+01:00","XMP-dc:Title":"A photo","ExifTool:ExifToolVersion":13}]'"#;

#[test]
fn returns_type_exif_and_tags_without_changing_input() {
    let mut f = Fixture::new();
    f.tool(JPEG);
    let path = f.file("image.JPEG");
    let response = f.probe(vec![path.clone()], false).unwrap();
    let report = &response.files[0];
    assert_eq!(report.path, path);
    assert_eq!(report.file_type.as_deref(), Some("JPEG"));
    assert_eq!(report.mime_type.as_deref(), Some("image/jpeg"));
    assert!(!report.extension_mismatch);
    assert_eq!(report.unreadable, None);
    assert_eq!(report.date_taken_ms, Some(1_767_225_600_123));
    assert_eq!(report.tags["IFD0:Model"], "Camera");
    assert_eq!(report.tags["Composite:GPSLatitude"], -10.5);
    assert_eq!(report.tags["File:ImageWidth"], 640);
    assert_eq!(report.tags["XMP-dc:Title"], "A photo");
    assert!(!report.tags.contains_key("SourceFile"));
    assert_eq!(fs::read(path).unwrap(), b"fake header");
    assert_eq!(f.ctx.progress_calls, 1);
}

#[test]
fn only_problems_keeps_unreadable_and_mismatched_files_in_order() {
    let mut f = Fixture::new();
    f.tool(JPEG);
    let normal = f.file("ok.jfif");
    let no_extension = f.file("no-extension");
    let missing = f.dir.path().join("missing.jpg");
    let wrong = f.file("wrong.mp3");
    let directory = f.dir.path().to_owned();
    let response = f
        .probe(
            vec![
                normal,
                no_extension,
                missing.clone(),
                wrong.clone(),
                directory,
            ],
            true,
        )
        .unwrap();
    assert_eq!(response.files.len(), 3);
    assert_eq!(response.files[0].path, missing);
    assert!(response.files[0].unreadable.is_some());
    assert_eq!(response.files[1].path, wrong);
    assert!(response.files[1].extension_mismatch);
    assert!(response.files[1].unreadable.is_none());
    assert_eq!(
        response.files[2].unreadable.as_deref(),
        Some("expected a regular file")
    );
    assert_eq!(f.ctx.progress_calls, 5);
    assert_eq!(
        f.ctx
            .logs
            .iter()
            .filter(|line| line.level == Level::Yellow)
            .count(),
        2
    );
}

#[test]
fn repeated_job_id_reads_current_headers() {
    let mut f = Fixture::new();
    f.tool(r#"for input do :; done; cat "$input""#);
    let path = f.file("audio.mp3");
    for title in ["first", "second"] {
        fs::write(&path, format!(r#"[{{"File:FileType":"MP3","MPEG:AudioBitrate":128000,"MPEG:AudioChannels":2,"ID3v2_3:Title":"{title}","ID3v2_3:Artist":"Artist","ID3v2_3:Album":"Album"}}]"#)).unwrap();
        let response = f.probe(vec![path.clone()], false).unwrap();
        let tags = &response.files[0].tags;
        assert_eq!(tags["ID3v2_3:Title"], title);
        assert_eq!(tags["ID3v2_3:Artist"], "Artist");
        assert_eq!(tags["ID3v2_3:Album"], "Album");
        assert_eq!(tags["MPEG:AudioBitrate"], 128000);
        assert_eq!(tags["MPEG:AudioChannels"], 2);
    }
    assert!(!f.ctx.data_dir.join("jobs").exists());
}

#[test]
fn reports_tool_diagnostics_and_unknown_headers() {
    let mut f = Fixture::new();
    let path = f.file("bad.jpg");
    for (body, reason) in [
        (
            r#"printf '%s\n' '[{"ExifTool:Error":"Unknown file type"}]'; exit 1"#,
            "Unknown file type",
        ),
        (
            r#"printf '%s\n' '[{"ExifTool:Warning":"Truncated header","File:FileType":"JPEG"}]'"#,
            "Truncated header",
        ),
        (r#"printf '%s\n' '[{}]'"#, "unrecognized file header"),
        ("printf broken", "invalid ExifTool JSON output"),
        ("exit 9", "ExifTool failed: exit status: 9"),
    ] {
        f.tool(body);
        let response = f.probe(vec![path.clone()], true).unwrap();
        assert_eq!(response.files[0].unreadable.as_deref(), Some(reason));
    }
}

#[test]
fn cleans_only_old_crash_temps_and_logs_each_removal() {
    let mut f = Fixture::new();
    let old = f.ctx.data_dir.join(".output.tmp-dead");
    let fresh = f.ctx.data_dir.join(".output.tmp-fresh");
    let ordinary = f.ctx.data_dir.join("output.tmp-dead");
    let subdir = f.ctx.data_dir.join(".folder.tmp-dead");
    fs::create_dir(&subdir).unwrap();
    for name in [&old, &fresh, &ordinary] {
        fs::File::create(name).unwrap();
    }
    for name in [&old, &ordinary, &subdir] {
        fs::File::open(name)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3601))
            .unwrap();
    }

    let missing = f.dir.path().join("missing");
    f.probe(vec![missing], false).unwrap();
    assert!(!old.exists());
    assert!(fresh.exists());
    assert!(ordinary.exists());
    assert!(subdir.is_dir());
    assert_eq!(
        f.ctx
            .logs
            .iter()
            .filter(|line| line.level == Level::Info)
            .count(),
        1
    );
}

#[test]
fn rejects_no_paths_and_bad_tool_settings() {
    let mut f = Fixture::new();
    assert!(matches!(f.probe(vec![], false), Err(Error::NoPaths)));
    let path = f.file("image.jpg");
    for value in [" ", "\0"] {
        f.ctx.settings.insert("exiftool_path".into(), value.into());
        assert!(matches!(
            f.probe(vec![path.clone()], false),
            Err(Error::InvalidToolPath(_))
        ));
    }
    f.ctx.settings.insert(
        "exiftool_path".into(),
        f.dir.path().join("missing-tool").to_str().unwrap().into(),
    );
    assert!(matches!(
        f.probe(vec![path], false),
        Err(Error::StartTool(_))
    ));
}

#[test]
fn returns_cleanup_errors() {
    let mut f = Fixture::new();
    fs::remove_dir(&f.ctx.data_dir).unwrap();
    assert!(matches!(f.probe(vec![], false), Err(Error::Cleanup(_))));
}

#[test]
fn returns_early_when_stopping() {
    let mut f = Fixture::new();
    f.ctx.stop_after_emits = Some(0);
    let image = f.file("image.jpg");
    let response = f.probe(vec![image], false).unwrap();
    assert!(response.stopped);
    assert!(response.files.is_empty());
    assert_eq!(f.ctx.progress_calls, 0);
}

#[test]
fn identifies_card_headers_without_reading_entries() {
    let mut f = Fixture::new();
    f.tool("exit 99");
    let contact = f.file("contact.txt");
    let calendar = f.file("calendar.ics");
    fs::write(&contact, b"begin:vcard\r\nFN:Private\r\n").unwrap();
    fs::write(&calendar, b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\n").unwrap();
    let response = f.probe(vec![contact, calendar], false).unwrap();
    assert_eq!(response.files[0].file_type.as_deref(), Some("VCard"));
    assert_eq!(
        response.files[1].mime_type.as_deref(),
        Some("text/calendar")
    );
    assert!(response.files[0].extension_mismatch);
    assert!(!response.files[1].extension_mismatch);
    for report in response.files {
        assert!(report.tags.is_empty());
        assert!(report.unreadable.is_none());
    }
}

#[test]
fn limits_tool_output() {
    let mut f = Fixture::new();
    f.tool(r#"for input do :; done; exec cat "$input""#);
    let path = f.file("large.png");
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(8 * 1024 * 1024 + 1)
        .unwrap();
    let response = f.probe(vec![path], true).unwrap();
    assert_eq!(
        response.files[0].unreadable.as_deref(),
        Some("ExifTool output exceeds 8 MiB")
    );
}
