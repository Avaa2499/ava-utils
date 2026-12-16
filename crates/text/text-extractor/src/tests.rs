use super::*;
use au_core::TestCtx;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;
use tempfile::TempDir;
use zip::write::SimpleFileOptions;

static SCRIPT_ACCESS: Mutex<()> = Mutex::new(());

struct Scratch {
    ctx: TestCtx<Response>,
    root: TempDir,
}

impl Scratch {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let ctx = TestCtx::new(root.path().join("data"));
        Self { ctx, root }
    }

    fn file(&self, name: &str, contents: impl AsRef<[u8]>) -> PathBuf {
        let path = self.root.path().join(name);
        fs::write(&path, contents).unwrap();
        path
    }

    fn archive(&self, name: &str, entries: &[(&str, &str)]) -> PathBuf {
        let path = self.root.path().join(name);
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, contents) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(contents.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    fn tool(&mut self, setting: &str, script: &str) {
        let _access = SCRIPT_ACCESS
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let path = self.file(setting, format!("#!/bin/sh\n{script}\n"));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        self.ctx
            .settings
            .insert(setting.into(), path.to_str().unwrap().into());
    }

    fn extract(&mut self, path: PathBuf, words_per_minute: Option<u64>) -> Result<Response, Error> {
        let _access = SCRIPT_ACCESS
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        run(
            Request::Extract {
                path,
                words_per_minute,
            },
            &mut self.ctx,
        )
    }
}

fn text(response: Response) -> String {
    match response {
        Response::Text { text, warnings, .. } => {
            assert!(warnings.is_empty(), "{warnings:?}");
            text
        }
        other => panic!("expected text, got {other:?}"),
    }
}

#[test]
fn markdown_keeps_blocks_table_rows_and_reading_statistics() {
    let mut scratch = Scratch::new();
    let original = "# Title\n\nSome **bold** text.\n\n| A | B |\n| - | - |\n| one | two |\n";
    let path = scratch.file("input.MD", original);
    assert_eq!(
        scratch.extract(path.clone(), Some(120)).unwrap(),
        Response::Text {
            text: "Title\n\nSome bold text.\n\nA\tB\none\ttwo".into(),
            word_count: 8,
            reading_time_ms: 4000,
            warnings: vec![]
        }
    );
    assert_eq!(fs::read_to_string(path).unwrap(), original);
    assert!(scratch.ctx.progress_calls > 1);
}

#[test]
fn html_decodes_entities_and_omits_hidden_text() {
    let mut scratch = Scratch::new();
    let path = scratch.file("input.html",
        "<title>Metadata</title><script>run()</script><h1>Heading</h1>\n<p>A &amp; <em>B</em><br>C</p><p hidden>secret</p><p>End</p>");
    assert_eq!(
        text(scratch.extract(path, None).unwrap()),
        "Heading\n\nA & B\nC\n\nEnd"
    );
}

#[test]
fn repeated_job_reads_fresh_and_uses_default_speed() {
    let mut scratch = Scratch::new();
    let path = scratch.file("input.md", "One");
    assert_eq!(
        scratch.extract(path.clone(), None).unwrap(),
        Response::Text {
            text: "One".into(),
            word_count: 1,
            reading_time_ms: 261,
            warnings: vec![]
        }
    );
    fs::write(&path, "Two words").unwrap();
    assert_eq!(text(scratch.extract(path, None).unwrap()), "Two words");
    assert_eq!(fs::read_dir(&scratch.ctx.data_dir).unwrap().count(), 0);
}

#[test]
fn reads_docx_runs_entities_and_table_rows() {
    let mut scratch = Scratch::new();
    let path = scratch.archive(
        "input.docx",
        &[(
            "word/document.xml",
            r#"
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:body>
<w:p><w:r><w:t>Head</w:t></w:r></w:p>
<w:p><w:r><w:t>One &amp; </w:t></w:r><w:r><w:t>two</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
<w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body></w:document>"#,
        )],
    );
    assert_eq!(
        text(scratch.extract(path, None).unwrap()),
        "Head\n\nOne & two\n\nA\tB"
    );
}

#[test]
fn reads_odt_headings_inline_text_and_table_rows() {
    let mut scratch = Scratch::new();
    let path = scratch.archive("input.odt", &[("content.xml", r#"
<o:document-content xmlns:o="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
 xmlns:t="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
 xmlns:b="urn:oasis:names:tc:opendocument:xmlns:table:1.0">
<o:body><o:text>
<t:h>Title</t:h><t:p>Say<t:s t:c="2"/><t:span>hello</t:span><t:line-break/>Again</t:p>
<b:table><b:table-row><b:table-cell><t:p>Left</t:p></b:table-cell><b:table-cell><t:p>Right</t:p></b:table-cell></b:table-row></b:table>
</o:text></o:body></o:document-content>"#)]);
    assert_eq!(
        text(scratch.extract(path, None).unwrap()),
        "Title\n\nSay  hello\nAgain\n\nLeft\tRight"
    );
}

#[test]
fn reads_epub_in_spine_order_and_reports_skipped_items() {
    let mut scratch = Scratch::new();
    let path = scratch.archive("input.epub", &[
        ("META-INF/container.xml", r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OPS/book.opf"/></rootfiles></container>"#),
        ("OPS/book.opf", r#"<package xmlns="http://www.idpf.org/2007/opf"><manifest>
          <item id="last" href="../Text/final%20chapter.xhtml"/>
          <item id="first" href="first.xhtml"/>
          <item id="remote" href="https://example.invalid/remote.xhtml"/>
        </manifest><spine><itemref idref="first"/><itemref idref="remote"/>
          <itemref idref="absent"/><itemref idref="last"/></spine></package>"#),
        ("Text/final chapter.xhtml", "<h2>Second</h2><p>Last page.</p>"),
        ("OPS/first.xhtml", "<h1>First</h1><p>Opening page.</p>"),
    ]);
    let Response::Text { text, warnings, .. } = scratch.extract(path, None).unwrap() else {
        panic!("expected text");
    };
    assert_eq!(text, "First\n\nOpening page.\n\nSecond\n\nLast page.");
    assert_eq!(warnings.len(), 2);
    assert!(warnings[0].contains("remote"));
    assert!(warnings[1].contains("absent"));
    assert_eq!(
        scratch
            .ctx
            .logs
            .iter()
            .filter(|line| line.level == Level::Yellow)
            .count(),
        2
    );
}

#[test]
fn refuses_docx_member_over_the_limit() {
    let mut scratch = Scratch::new();
    let xml = format!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:body><w:p><w:r><w:t>{}</w:t></w:r></w:p></w:body></w:document>"#,
        " ".repeat(OUTPUT_LIMIT as usize + 1)
    );
    let path = scratch.archive("input.docx", &[("word/document.xml", &xml)]);
    assert!(matches!(
        scratch.extract(path, None),
        Err(Error::InvalidDocument(reason)) if reason == "word/document.xml: member exceeds 64 MiB"
    ));
}

#[test]
fn refuses_odt_member_over_the_limit() {
    let mut scratch = Scratch::new();
    let xml = format!(
        r#"<o:document-content xmlns:o="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
 xmlns:t="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
<o:body><o:text><t:p>{}</t:p></o:text></o:body></o:document-content>"#,
        " ".repeat(OUTPUT_LIMIT as usize + 1)
    );
    let path = scratch.archive("input.odt", &[("content.xml", &xml)]);
    assert!(matches!(
        scratch.extract(path, None),
        Err(Error::InvalidDocument(reason)) if reason == "content.xml: member exceeds 64 MiB"
    ));
}

#[test]
fn refuses_epub_whose_text_passes_the_limit() {
    let mut scratch = Scratch::new();
    let chapter = format!("<p>{}</p>", "a".repeat(33 * 1024 * 1024));
    let path = scratch.archive(
        "input.epub",
        &[
            ("META-INF/container.xml", r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OPS/book.opf"/></rootfiles></container>"#),
            ("OPS/book.opf", r#"<package xmlns="http://www.idpf.org/2007/opf"><manifest>
          <item id="one" href="one.xhtml"/><item id="two" href="two.xhtml"/>
        </manifest><spine><itemref idref="one"/><itemref idref="two"/></spine></package>"#),
            ("OPS/one.xhtml", &chapter),
            ("OPS/two.xhtml", &chapter),
        ],
    );
    assert!(matches!(
        scratch.extract(path, None),
        Err(Error::InvalidDocument(reason)) if reason == "text exceeds 64 MiB"
    ));
}

#[test]
fn pdf_keeps_text_layout_and_page_breaks() {
    let mut scratch = Scratch::new();
    scratch.tool(
        "pdftotext_path",
        r#"test "$1 $2 $3 $5" = "-layout -enc UTF-8 -" || exit 77
test -f "$4" || exit 78
printf 'A  B\nC  D\fNext page\f'"#,
    );
    let path = scratch.file("input.pdf", "%PDF-");
    assert_eq!(
        text(scratch.extract(path, None).unwrap()),
        "A  B\nC  D\n\nNext page"
    );
}

#[test]
fn image_only_pdf_needs_ocr_but_blank_pdf_does_not() {
    let mut scratch = Scratch::new();
    scratch.tool("pdftotext_path", "printf '\\f'");
    scratch.tool(
        "pdfimages_path",
        r#"test "$1" = "-list" || exit 77
printf 'page num type\n-------------\n'
case "$2" in *scan.pdf) printf '1 0 image\n';; esac"#,
    );
    let scan = scratch.file("scan.pdf", "%PDF-");
    let blank = scratch.file("blank.pdf", "%PDF-");
    assert_eq!(scratch.extract(scan, None).unwrap(), Response::NeedsOcr);
    assert_eq!(scratch.ctx.logs[0].level, Level::Info);
    assert_eq!(text(scratch.extract(blank, None).unwrap()), "");
}

#[test]
fn reads_legacy_word_from_configured_tool() {
    let mut scratch = Scratch::new();
    scratch.tool(
        "antiword_path",
        r#"test "$1 $2 $3 $4" = "-w 0 -m UTF-8.txt" || exit 77
test -f "$5" || exit 78
printf 'Legacy document\n'"#,
    );
    let path = scratch.file("input.doc", "legacy");
    assert_eq!(
        text(scratch.extract(path, None).unwrap()),
        "Legacy document"
    );
}

#[test]
fn returns_tool_errors_and_logs_unreadable_input() {
    let mut scratch = Scratch::new();
    let path = scratch.file("input.pdf", "invalid");
    scratch.ctx.settings.insert(
        "pdftotext_path".into(),
        scratch
            .root
            .path()
            .join("missing-tool")
            .to_str()
            .unwrap()
            .into(),
    );
    assert!(matches!(
        scratch.extract(path.clone(), None),
        Err(Error::ToolFailed { .. })
    ));
    scratch.tool("pdftotext_path", "exit 69");
    assert!(matches!(
        scratch.extract(path, None),
        Err(Error::ToolFailed { .. })
    ));
    assert_eq!(
        scratch
            .ctx
            .logs
            .iter()
            .filter(|line| line.level == Level::Yellow)
            .count(),
        2
    );
}

#[test]
fn rejects_bad_tool_settings() {
    let mut scratch = Scratch::new();
    let path = scratch.file("input.md", "");
    for setting in ["pdftotext_path", "pdfimages_path", "antiword_path"] {
        for bad in [" ", "bad\0path"] {
            scratch.ctx.settings.insert(setting.into(), bad.into());
            assert!(matches!(scratch.extract(path.clone(), None),
                Err(Error::InvalidSetting { name, .. }) if name == setting));
        }
        scratch.ctx.settings.remove(setting);
    }
}

#[test]
fn returns_request_and_document_errors() {
    let mut scratch = Scratch::new();
    let path = scratch.file("input.md", [0xff]);
    assert!(matches!(
        scratch.extract(path.clone(), Some(0)),
        Err(Error::InvalidReadingSpeed)
    ));
    assert!(matches!(
        scratch.extract(path, None),
        Err(Error::InvalidDocument(_))
    ));
    let unknown = scratch.file("input.png", "");
    assert!(matches!(
        scratch.extract(unknown, None),
        Err(Error::UnsupportedFormat(_))
    ));
    let missing = scratch.root.path().join("missing.md");
    assert!(matches!(scratch.extract(missing, None), Err(Error::Io(_))));
    let bad_zip = scratch.file("input.epub", "bad zip");
    assert!(matches!(
        scratch.extract(bad_zip, None),
        Err(Error::InvalidDocument(_))
    ));
    let bad_xml = scratch.archive("input.docx", &[("word/document.xml", "<broken>")]);
    assert!(matches!(
        scratch.extract(bad_xml, None),
        Err(Error::InvalidDocument(_))
    ));
}

#[test]
fn stops_before_reading() {
    let mut scratch = Scratch::new();
    let path = scratch.file("input.md", "Never read");
    scratch.ctx.stop_after_emits = Some(0);
    assert!(matches!(scratch.extract(path, None), Err(Error::Stopped)));
    assert_eq!(scratch.ctx.progress_calls, 0);
}

#[test]
fn cleans_only_old_temp_files_and_logs_once() {
    let mut scratch = Scratch::new();
    let old = scratch.ctx.data_dir.join(".output.tmp-old");
    let fresh = scratch.ctx.data_dir.join(".output.tmp-fresh");
    let other = scratch.ctx.data_dir.join("regular.tmp-old");
    for path in [&old, &fresh, &other] {
        fs::write(path, "").unwrap();
    }
    for path in [&old, &other] {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3601))
            .unwrap();
    }
    let path = scratch.file("input.md", "hello");
    scratch.extract(path, None).unwrap();
    assert!(!old.exists());
    assert!(fresh.exists());
    assert!(other.exists());
    assert_eq!(scratch.ctx.logs.len(), 1);
    assert_eq!(scratch.ctx.logs[0].level, Level::Info);
}
