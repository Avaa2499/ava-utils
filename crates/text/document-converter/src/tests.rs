use super::*;
use au_core::TestCtx;
use std::fs::{File, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;
use std::time::SystemTime;

static SCRIPT_ACCESS: Mutex<()> = Mutex::new(());

struct Scratch {
    _dir: tempfile::TempDir,
    ctx: TestCtx<Response>,
}

impl Scratch {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = TestCtx::new(dir.path());
        for setting in [
            "qpdf_path",
            "pdftk_path",
            "img2pdf_path",
            "ebook_convert_path",
        ] {
            ctx.settings.insert(
                setting.into(),
                dir.path().join(setting).to_str().unwrap().into(),
            );
        }
        Self { _dir: dir, ctx }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.ctx.data_dir.join(name)
    }

    fn input(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, contents).unwrap();
        path
    }

    fn script(&self, name: &str, body: &str) {
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.input(name, &format!("#!/bin/sh\nset -eu\n{body}\n"));
        fs::set_permissions(path, Permissions::from_mode(0o700)).unwrap();
    }

    fn run(&mut self, request: Request) -> Result<Response, Error> {
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        run(request, &mut self.ctx)
    }

    fn split(&self, pages: &str, output: &str) -> Request {
        Request::Split {
            input: self.path("form.pdf"),
            pages: pages.into(),
            output: output.into(),
        }
    }

    fn assert_document(&self, reply: Response, output: &str, data: &str) {
        assert_eq!(
            reply,
            Response {
                path: self.path(output),
                bytes: data.len() as u64
            }
        );
        assert_eq!(fs::read_to_string(reply.path).unwrap(), data);
    }
}

#[test]
fn split_selects_pages_and_replays_after_input_and_tool_are_removed() {
    let mut scratch = Scratch::new();
    let source = scratch.input("form.pdf", "original");
    scratch.script(
        "qpdf_path",
        r#"
        test "$1 $2 $4 $5" = "--empty --pages 1-3,5 --"
        test "$(cat "$3")" = original
        printf 'selected' > "$6"
    "#,
    );
    scratch.ctx.job_id = "../job".into();
    let request = scratch.split("1-3,5", "section.pdf");
    let reply = scratch.run(request).unwrap();
    assert_eq!(fs::read_to_string(&source).unwrap(), "original");
    fs::remove_file(source).unwrap();
    fs::remove_file(scratch.path("qpdf_path")).unwrap();
    assert_eq!(
        scratch.run(scratch.split("1-3,5", "section.pdf")).unwrap(),
        reply
    );
    scratch.assert_document(reply, "output/section.pdf", "selected");
    assert!(scratch.ctx.progress_calls >= 3);
    assert_eq!(
        scratch
            .ctx
            .logs
            .iter()
            .filter(|line| line.message.contains("Created document"))
            .count(),
        1
    );
    assert!(scratch.ctx.emitted.is_empty());
}

#[test]
fn joins_pdfs_in_order_in_configured_folder() {
    let mut scratch = Scratch::new();
    scratch.ctx.settings.insert(
        "output_folder".into(),
        scratch.path("custom").to_str().unwrap().into(),
    );
    let inputs = vec![
        scratch.input("one.pdf", "one"),
        scratch.input("two.pdf", "two"),
    ];
    scratch.script(
        "qpdf_path",
        r#"
        test "$1 $2 $5" = "--empty --pages --"
        cat "$3" "$4" > "$6"
    "#,
    );
    let reply = scratch
        .run(Request::Join {
            inputs,
            output: "joined.PDF".into(),
        })
        .unwrap();
    scratch.assert_document(reply, "custom/joined.PDF", "onetwo");
}

#[test]
fn fills_pdf_from_form_data() {
    let mut scratch = Scratch::new();
    let input = scratch.input("form.pdf", "PDF");
    let fields = scratch.input("data.xfdf", "fields");
    scratch.script(
        "pdftk_path",
        r#"
        test "$2 $4 $6" = "fill_form output dont_ask"
        cat "$1" "$3" > "$5"
    "#,
    );
    let reply = scratch
        .run(Request::Fill {
            input,
            fields,
            output: "filled.pdf".into(),
        })
        .unwrap();
    scratch.assert_document(reply, "output/filled.pdf", "PDFfields");
}

#[test]
fn places_images_in_pdf_in_order() {
    let mut scratch = Scratch::new();
    let images = vec![
        scratch.input("first.png", "1"),
        scratch.input("second.jpg", "2"),
    ];
    scratch.script(
        "img2pdf_path",
        r#"
        test "$3" = "--output"
        cat "$1" "$2" > "$4"
    "#,
    );
    let reply = scratch
        .run(Request::ImagesToPdf {
            images,
            output: "album.pdf".into(),
        })
        .unwrap();
    scratch.assert_document(reply, "output/album.pdf", "12");
}

#[test]
fn ebook_tool_gets_the_requested_extension_and_private_config_paths() {
    let mut scratch = Scratch::new();
    let input = scratch.input("book.mobi", "ebook");
    scratch.script(
        "ebook_convert_path",
        r#"
        test "$CALIBRE_CONFIG_DIRECTORY" = "${0%/*}/calibre-config"
        test "$CALIBRE_CACHE_DIRECTORY" = "${0%/*}/calibre-cache"
        case "$2" in *.epub) cat "$1" > "$2";; *) exit 8;; esac
    "#,
    );
    let reply = scratch
        .run(Request::ConvertEbook {
            input,
            output: "book.EPUB".into(),
        })
        .unwrap();
    scratch.assert_document(reply, "output/book.EPUB", "ebook");
}

#[test]
fn rejects_invalid_settings() {
    let mut scratch = Scratch::new();
    for (name, value) in [
        ("output_folder", ""),
        ("output_folder", "jobs"),
        ("output_folder", "jobs/out"),
        ("qpdf_path", "\0"),
        ("pdftk_path", ""),
        ("img2pdf_path", ""),
        ("ebook_convert_path", ""),
        ("job_memory_days", "-1"),
        ("job_memory_days", "18446744073709551615"),
    ] {
        let saved = scratch.ctx.settings.insert(name.into(), value.into());
        assert!(matches!(
            scratch.run(scratch.split("1", "new.pdf")),
            Err(Error::InvalidSetting { name: rejected, .. }) if rejected == name
        ));
        scratch.ctx.settings.remove(name);
        scratch
            .ctx
            .settings
            .extend(saved.map(|saved| (name.into(), saved)));
    }
}

#[test]
fn rejects_bad_requests_and_missing_input() {
    let mut scratch = Scratch::new();
    assert!(matches!(
        scratch.run(scratch.split("1", "new.pdf")),
        Err(Error::Io(_))
    ));
    let input = scratch.input("form.pdf", "PDF");
    for request in [
        scratch.split("1,0", "new.pdf"),
        scratch.split("1--2", "new.pdf"),
        scratch.split("1", "../new.pdf"),
        scratch.split("1", ".hidden.tmp-new.pdf"),
        scratch.split("1", "new.txt"),
        scratch.split("1", "no-extension"),
        Request::Join {
            inputs: vec![input],
            output: "new.pdf".into(),
        },
        Request::ImagesToPdf {
            images: vec![],
            output: "new.pdf".into(),
        },
        Request::ImagesToPdf {
            images: vec![scratch.path("")],
            output: "new.pdf".into(),
        },
        Request::ConvertEbook {
            input: scratch.path("book.epub"),
            output: "new.EPUB".into(),
        },
    ] {
        assert!(matches!(
            scratch.run(request),
            Err(Error::InvalidRequest(_))
        ));
    }
    scratch.ctx.job_id.clear();
    assert!(matches!(
        scratch.run(scratch.split("1", "new.pdf")),
        Err(Error::InvalidRequest(_))
    ));
}

#[test]
fn refuses_to_replace_existing_files_including_the_input() {
    let mut scratch = Scratch::new();
    scratch
        .ctx
        .settings
        .insert("output_folder".into(), ".".into());
    let input = scratch.input("form.pdf", "original");
    assert!(matches!(
        scratch.run(scratch.split("1", "form.pdf")),
        Err(Error::OutputExists(path)) if path == input
    ));
    assert_eq!(fs::read_to_string(input).unwrap(), "original");
}

#[test]
fn preserves_a_file_created_by_another_writer_during_conversion() {
    let mut scratch = Scratch::new();
    scratch.input("form.pdf", "original");
    scratch.script(
        "qpdf_path",
        r#"
        printf 'other writer' > "${6%/*}/new.pdf"
        printf 'converted' > "$6"
    "#,
    );
    assert!(matches!(
        scratch.run(scratch.split("1", "new.pdf")),
        Err(Error::OutputExists(_))
    ));
    assert_eq!(
        fs::read_to_string(scratch.path("output/new.pdf")).unwrap(),
        "other writer"
    );
    assert!(!scratch.path("jobs/.pending").exists());
    assert_eq!(fs::read_dir(scratch.path("output")).unwrap().count(), 1);
}

#[test]
fn reports_missing_failed_and_empty_tools_without_leaving_output() {
    let mut scratch = Scratch::new();
    scratch.input("form.pdf", "original");
    assert!(matches!(
        scratch.run(scratch.split("1", "new.pdf")),
        Err(Error::Tool { .. })
    ));
    scratch.script(
        "qpdf_path",
        r#"printf partial > "$6"; echo "broken PDF" >&2; exit 9"#,
    );
    assert!(matches!(
        scratch.run(scratch.split("1", "new.pdf")),
        Err(Error::Tool { detail, .. }) if detail.contains("broken PDF")
    ));
    assert!(
        scratch
            .ctx
            .logs
            .iter()
            .any(|line| line.level == Level::Yellow)
    );
    scratch.script("qpdf_path", "exit 0");
    assert!(matches!(
        scratch.run(scratch.split("1", "new.pdf")),
        Err(Error::Tool { .. })
    ));
    assert_eq!(fs::read_dir(scratch.path("output")).unwrap().count(), 0);
}

#[test]
fn stops_before_starting_a_tool() {
    let mut scratch = Scratch::new();
    scratch.input("form.pdf", "original");
    scratch.ctx.stop_after_emits = Some(0);
    assert!(matches!(
        scratch.run(scratch.split("1", "new.pdf")),
        Err(Error::Stopped)
    ));
    assert!(!scratch.path("output/new.pdf").exists());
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
fn removes_only_old_temps_and_expired_replies() {
    let mut scratch = Scratch::new();
    scratch.input("form.pdf", "original");
    fs::create_dir(scratch.path("output")).unwrap();
    fs::create_dir(scratch.path("jobs")).unwrap();
    for name in [
        ".root.tmp-old",
        "output/.result.tmp-old",
        "jobs/.pending.tmp-old",
    ] {
        age(&scratch.input(name, "old"), 3601);
    }
    let fresh = scratch.input("output/.result.tmp-fresh", "fresh");
    let default_kept = scratch.input("jobs/job-1234", "recent reply");
    age(&default_kept, 2 * 86_400);
    let default_removed = scratch.input("jobs/job-5678", "old reply");
    age(&default_removed, 8 * 86_400);
    assert!(matches!(
        scratch.run(scratch.split("1", "new.pdf")),
        Err(Error::Tool { .. })
    ));
    assert!(fresh.exists());
    assert!(default_kept.exists());
    assert!(!default_removed.exists());
    assert_eq!(
        scratch
            .ctx
            .logs
            .iter()
            .filter(|line| line.level == Level::Info && line.message.contains(".tmp-"))
            .count(),
        3
    );

    scratch
        .ctx
        .settings
        .insert("job_memory_days".into(), "1".into());
    assert!(matches!(
        scratch.run(scratch.split("1", "new.pdf")),
        Err(Error::Tool { .. })
    ));
    assert!(!default_kept.exists());
}

#[test]
fn recovers_before_and_after_output_rename_without_starting_the_tool() {
    for published in [false, true] {
        let mut scratch = Scratch::new();
        let expected = jobs::simulate_crash(&scratch.ctx.data_dir, published);
        let reply = scratch.run(scratch.split("1", "new.pdf")).unwrap();
        assert_eq!(reply, expected);
        scratch.assert_document(reply, "output/recovered.pdf", "converted");
        assert!(!scratch.path("jobs/.pending").exists());
        assert!(!scratch.path("output/.recovered.pdf.tmp-crash").exists());
    }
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
fn quarantines_a_changed_stage_and_carries_on() {
    let mut scratch = Scratch::new();
    jobs::simulate_crash(&scratch.ctx.data_dir, false);
    fs::remove_file(scratch.path("output/.recovered.pdf.tmp-crash")).unwrap();
    jobs::recover(&scratch.path("jobs"), &mut scratch.ctx).unwrap();
    assert!(!scratch.path("jobs/.pending").exists());
    assert_eq!(failed_journals(&scratch.path("jobs")).len(), 1);
    assert!(scratch.ctx.logs.iter().any(|line| line.level == Level::Red));
}

#[test]
fn quarantines_a_damaged_pending_journal_and_carries_on() {
    let mut scratch = Scratch::new();
    scratch.input("form.pdf", "original");
    scratch.script("qpdf_path", r#"printf 'converted' > "$6""#);
    let jobs = scratch.path("jobs");
    fs::create_dir_all(&jobs).unwrap();

    fs::write(jobs.join(".pending"), b"not a journal").unwrap();
    scratch.ctx.job_id = "first".into();
    let reply = scratch.run(scratch.split("1", "first.pdf")).unwrap();
    scratch.assert_document(reply, "output/first.pdf", "converted");
    assert!(!jobs.join(".pending").exists());
    let failed = failed_journals(&jobs);
    assert_eq!(failed.len(), 1);
    assert_eq!(fs::read(&failed[0]).unwrap(), b"not a journal");
    assert!(scratch.ctx.logs.iter().any(|line| line.level == Level::Red));

    fs::write(jobs.join(".pending"), b"broken again").unwrap();
    scratch.ctx.job_id = "second".into();
    let reply = scratch.run(scratch.split("1", "second.pdf")).unwrap();
    scratch.assert_document(reply, "output/second.pdf", "converted");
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
    let jobs = scratch.path("jobs");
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
        jobs::recover(&jobs, &mut scratch.ctx),
        Err(Error::Io(_))
    ));
    let mut permissions = fs::metadata(&jobs).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&jobs, permissions).unwrap();
    assert_eq!(fs::read(jobs.join(".pending")).unwrap(), b"not a journal");
}

#[test]
fn stops_while_waiting_for_the_job_lock() {
    let mut scratch = Scratch::new();
    let jobs = scratch.path("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let held = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(jobs.join(".lock"))
        .unwrap();
    held.lock().unwrap();
    scratch.ctx.stop_after_emits = Some(0);
    let start = std::time::Instant::now();
    assert!(matches!(
        scratch.run(scratch.split("1", "new.pdf")),
        Err(Error::Stopped)
    ));
    assert!(start.elapsed() < Duration::from_secs(2));
    held.unlock().unwrap();
}

#[test]
fn keeps_a_temp_file_named_by_a_failed_journal() {
    let mut scratch = Scratch::new();
    scratch.input("form.pdf", "original");
    scratch.script("qpdf_path", r#"printf 'converted' > "$6""#);
    let jobs = scratch.path("jobs");
    let output = scratch.path("output");
    fs::create_dir_all(&jobs).unwrap();
    fs::create_dir_all(&output).unwrap();
    let kept = output.join(".kept.pdf.tmp-1-0");
    let dropped = output.join(".dropped.pdf.tmp-1-0");
    for path in [&kept, &dropped] {
        fs::write(path, "staged").unwrap();
        age(path, 3_601);
    }
    let record = serde_json::json!({ "staged": kept.clone() });
    fs::write(
        jobs.join(".pending.failed-1"),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();

    scratch.run(scratch.split("1", "new.pdf")).unwrap();
    assert!(kept.is_file());
    assert!(!dropped.exists());
}
