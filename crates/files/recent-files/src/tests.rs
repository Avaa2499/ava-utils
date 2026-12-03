use super::*;
use au_core::TestCtx;
use std::sync::atomic::{AtomicU64, Ordering};

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let folder =
                std::env::temp_dir().join(format!("au-recent-files-{}-{id}", std::process::id()));
            match fs::create_dir(&folder) {
                Ok(()) => return Self(TestCtx::new(folder).with_setting("file", "history.xbel")),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn write(&self, body: &str) {
        fs::write(self.0.data_dir.join("history.xbel"), body).unwrap();
    }

    fn list(&mut self) -> Result<Response, Error> {
        run(Request::List, &mut self.0)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
}

fn xbel(bookmarks: &str) -> String {
    format!(
        r#"<?xml version="1.0"?><xbel version="1.0" xmlns:b="http://www.freedesktop.org/standards/desktop-bookmarks">{bookmarks}</xbel>"#
    )
}

fn bookmark(href: &str, times: &str, apps: &str) -> String {
    format!(
        r#"<bookmark href="{href}" {times}><info><metadata owner="http://freedesktop.org"><b:applications>{apps}</b:applications></metadata></info></bookmark>"#
    )
}

fn app(name: &str, modified: &str) -> String {
    format!(r#"<b:application name="{name}" modified="{modified}" exec="ignored %u" count="1"/>"#)
}

#[test]
fn lists_newest_first_with_the_latest_app_and_leaves_source_intact() {
    let mut scratch = Scratch::new();
    let older = bookmark(
        "file:///tmp/old",
        "",
        &app("editor", "1970-01-01T00:00:00Z"),
    );
    let newer = bookmark(
        "file:///tmp/A%20%26%20B?x=1&amp;y=2",
        r#"visited="1970-01-02T00:00:00Z""#,
        &(app("Viewer &amp; Editor", "1970-01-01T01:00:01.234567+01:00")
            + &app("older-app", "1970-01-01T00:00:01.234001Z")),
    );
    let source = xbel(&(older + &newer));
    scratch.write(&source);

    let result = scratch.list().unwrap();
    assert_eq!(
        result.files,
        [
            RecentFile {
                uri: "file:///tmp/A%20%26%20B?x=1&y=2".into(),
                opened_ms: 1234,
                app: "Viewer & Editor".into(),
            },
            RecentFile {
                uri: "file:///tmp/old".into(),
                opened_ms: 0,
                app: "editor".into(),
            },
        ]
    );
    assert!(result.warnings.is_empty());
    assert_eq!(scratch.0.progress_calls, 6);
    assert_eq!(
        fs::read_to_string(scratch.0.data_dir.join("history.xbel")).unwrap(),
        source
    );
    assert!(!scratch.0.data_dir.join("jobs").exists());
}

#[test]
fn uses_bookmark_time_for_one_undated_app() {
    let mut scratch = Scratch::new();
    scratch.write(&xbel(&bookmark(
        "sftp://host/path",
        r#"visited="1969-12-31T23:59:59.750Z" modified="1970-01-02T00:00:00Z""#,
        r#"<b:application name="kate"/>"#,
    )));
    let result = scratch.list().unwrap();
    assert_eq!(result.files[0].opened_ms, -250);
    assert_eq!(result.files[0].app, "kate");
    assert!(result.warnings.is_empty());
}

#[test]
fn reports_bad_entries_and_continues() {
    let mut scratch = Scratch::new();
    let no_href = "<bookmark/>";
    let bad_apps = bookmark(
        "file:///tmp/bad-apps",
        "",
        &(app("bad-time", "yesterday") + &app("", "1970-01-01T00:00:00Z")),
    );
    let unrelated = bookmark(
        "file:///tmp/other-namespace",
        "",
        r#"<application xmlns="urn:other" name="fake" modified="1970-01-01T00:00:00Z"/>"#,
    );
    let good = bookmark("file:///tmp/good", "", &app("kate", "1970-01-01T00:00:00Z"));
    scratch.write(&xbel(&format!("{no_href}{bad_apps}{unrelated}{good}")));
    let result = scratch.list().unwrap();
    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].uri, "file:///tmp/good");
    assert_eq!(result.warnings.len(), 5);
    for (warning, line) in result.warnings.iter().zip(&scratch.0.logs) {
        assert_eq!(line.level, Level::Yellow);
        assert_eq!(&line.message, warning);
    }
}

#[test]
fn reads_fresh_with_the_same_job_id_and_accepts_an_absolute_path() {
    let mut scratch = Scratch::new();
    let path = scratch.0.data_dir.join("history.xbel");
    scratch
        .0
        .settings
        .insert("file".into(), path.to_str().unwrap().into());
    scratch.write("<xbel/>");
    assert_eq!(scratch.list().unwrap(), Response::default());
    scratch.write(&xbel(&bookmark(
        "file:///tmp/new",
        "",
        &app("kate", "1970-01-01T00:00:00Z"),
    )));
    assert_eq!(scratch.list().unwrap().files.len(), 1);
}

#[test]
fn rejects_bad_file_settings() {
    let mut scratch = Scratch::new();
    for value in ["", "  ", "~someone/file", "file\0name"] {
        scratch.0.settings.insert("file".into(), value.into());
        assert!(matches!(
            scratch.list(),
            Err(Error::InvalidFileSetting(actual)) if actual == value
        ));
    }
}

#[test]
fn returns_the_path_and_io_error_when_the_source_is_missing() {
    let mut scratch = Scratch::new();
    assert!(matches!(
        scratch.list(),
        Err(Error::Open { path, source })
            if path == scratch.0.data_dir.join("history.xbel")
                && source.kind() == io::ErrorKind::NotFound
    ));
}

#[test]
fn rejects_non_xbel_and_incomplete_documents() {
    let mut scratch = Scratch::new();
    for source in ["", "<html/>", "<xbel>", "<xbel/><xbel/>", "junk<xbel/>"] {
        scratch.write(source);
        assert!(matches!(scratch.list(), Err(Error::InvalidXbel(_))));
    }
}

#[test]
fn returns_an_xml_error_for_mismatched_tags() {
    let mut scratch = Scratch::new();
    scratch.write("<xbel><bookmark></xbel>");
    assert!(matches!(scratch.list(), Err(Error::Xml(_))));
}

#[test]
fn cleans_old_temp_files_in_the_crate_folder_only() {
    let mut scratch = Scratch::new();
    let data = &scratch.0.data_dir;
    let elsewhere = data.join("external");
    fs::create_dir(&elsewhere).unwrap();
    let old = data.join(".history.xbel.tmp-old");
    let young = data.join(".history.xbel.tmp-young");
    let external_temp = elsewhere.join(".history.xbel.tmp-external");
    let source = data.join(".history.xbel.tmp-source");
    for path in [&old, &external_temp, &source] {
        fs::write(path, "<xbel/>").unwrap();
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3601))
            .unwrap();
    }
    fs::write(&young, "").unwrap();
    scratch
        .0
        .settings
        .insert("file".into(), source.to_str().unwrap().into());
    assert_eq!(scratch.list().unwrap(), Response::default());
    assert!(!old.exists());
    for path in [young, external_temp, source] {
        assert!(path.is_file());
    }
    assert_eq!(scratch.0.logs.len(), 1);
    assert_eq!(scratch.0.logs[0].level, Level::Info);
}

#[test]
fn returns_early_when_stopped() {
    let mut scratch = Scratch::new();
    scratch.0.stop_after_emits = Some(0);
    assert_eq!(scratch.list().unwrap(), Response::default());
    assert_eq!(scratch.0.progress_calls, 0);
    assert!(scratch.0.emitted.is_empty());
}
