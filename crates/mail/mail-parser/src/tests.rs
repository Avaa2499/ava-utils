use std::fs::FileTimes;
use std::sync::atomic::{AtomicU64, Ordering};

use au_core::TestCtx;

use super::*;

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("au-mail-parser-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(TestCtx::new(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn parse(&mut self, bytes: &[u8]) -> Result<Response, Error> {
        run(
            Request::Parse {
                source: Source::Bytes(bytes.to_vec()),
            },
            &mut self.0,
        )
    }

    fn file(&mut self, path: PathBuf) -> Result<Response, Error> {
        run(
            Request::Parse {
                source: Source::File(path),
            },
            &mut self.0,
        )
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
}

#[test]
fn decodes_headers_addresses_date_and_body() {
    let mut scratch = Scratch::new();
    let reply = scratch
        .parse(
            b"From: =?windows-1252?Q?Andr=E9?= <andre@example.test>\r\n\
To: Group: first@example.test,\r\n second@example.test;\r\n\
Cc: copy@example.test\r\nBcc: blind@example.test\r\n\
Subject: =?UTF-8?B?Q2Fmw6k=?=\r\nDate: Wed, 31 Dec 1969 18:59:59 -0500\r\n\
Content-Type: text/plain; charset=windows-1252\r\n\
Content-Transfer-Encoding: quoted-printable\r\n\r\nCaf=E9 =80",
        )
        .unwrap();
    assert_eq!(
        reply.sender,
        [Address {
            name: Some("André".into()),
            address: "andre@example.test".into()
        }]
    );
    assert_eq!(
        reply
            .recipients
            .iter()
            .map(|addr| addr.address.as_str())
            .collect::<Vec<_>>(),
        ["first@example.test", "second@example.test"]
    );
    assert_eq!(reply.cc[0].address, "copy@example.test");
    assert_eq!(reply.bcc[0].address, "blind@example.test");
    assert_eq!(reply.subject.as_deref(), Some("Café"));
    assert_eq!(reply.date_ms, Some(-1000));
    assert_eq!(reply.body, "Café €");
    assert!(reply.warnings.is_empty());
    assert_eq!(scratch.0.progress_calls, 1);
}

#[test]
fn renders_html_only_mail_as_text() {
    let mut scratch = Scratch::new();
    let reply = scratch.parse(b"Content-Type: text/html\n\n<html><head><style>p { color: red }</style></head><body>\
<p>Read &amp; keep <b>this</b>.</p><script>doSomething()</script><img src=\"https://invalid.test/image\" alt=\"Figure\"></body></html>").unwrap();
    assert!(reply.body.contains("Read & keep this."));
    assert!(!reply.body.contains("doSomething"));
    assert!(!reply.body.contains("<p>"));
    assert!(!reply.body.contains("invalid.test"));
    assert!(reply.warnings.is_empty());
}

#[test]
fn prefers_plain_alternative_and_keeps_attachments() {
    let mut scratch = Scratch::new();
    let reply = scratch.parse(b"Content-Type: multipart/mixed; boundary=outer\n\n\
--outer\nContent-Type: multipart/alternative; boundary=inner\n\n\
--inner\nContent-Type: text/html\n\n<b>HTML version</b>\n\
--inner\nContent-Type: text/plain\n\nPlain version\n--inner--\n\
--outer\nContent-Type: text/plain\nContent-Disposition: attachment; filename*=UTF-8''caf%C3%A9.txt\n\
Content-Transfer-Encoding: base64\n\nAAEC/w==\n--outer--\n").unwrap();
    assert_eq!(reply.body, "Plain version");
    assert_eq!(reply.attachments[0].filename.as_deref(), Some("café.txt"));
    assert_eq!(reply.attachments[0].media_type, "text/plain");
    assert_eq!(reply.attachments[0].bytes, [0, 1, 2, 255]);
    assert_eq!(scratch.0.progress_calls, 5);
}

#[test]
fn parses_embedded_mail_without_mixing_bodies() {
    let mut scratch = Scratch::new();
    let reply = scratch
        .parse(
            b"Content-Type: multipart/mixed; boundary=outer\n\n\
--outer\n\nOuter text\n\
--outer\nContent-Type: message/rfc822\n\n\
Subject: Inner mail\nContent-Type: text/html\n\n<p>Inner &amp; text</p>\n--outer--\n",
        )
        .unwrap();
    assert_eq!(reply.body, "Outer text");
    let attachment = &reply.attachments[0];
    assert!(attachment.bytes.starts_with(b"Subject: Inner mail\n"));
    let inner = attachment.message.as_ref().unwrap();
    assert_eq!(inner.subject.as_deref(), Some("Inner mail"));
    assert_eq!(inner.body.trim(), "Inner & text");
}

#[test]
fn reports_bad_headers_and_parts_and_keeps_readable_data() {
    let mut scratch = Scratch::new();
    let reply = scratch
        .parse(
            b" orphan\nBroken header line\nFrom: invalid\nTo: good@example.test\nDate: nonsense\n\
Content-Type: multipart/mixed; boundary=x\n\n\
--x\nContent-Type: application/octet-stream\nContent-Transfer-Encoding: base64\n\n!!!!\n\
--x\nContent-Type: message/rfc822\n\n\rbroken\n\
--x\n\nGood text\n--x--\n",
        )
        .unwrap();
    assert_eq!(reply.recipients[0].address, "good@example.test");
    assert!(reply.sender.is_empty());
    assert_eq!(reply.date_ms, None);
    assert_eq!(reply.body, "Good text");
    assert_eq!(reply.attachments.len(), 1);
    assert!(reply.attachments[0].message.is_none());
    assert_eq!(reply.warnings.len(), 6);
    assert_eq!(scratch.0.logs.len(), reply.warnings.len());
    assert!(
        scratch
            .0
            .logs
            .iter()
            .all(|line| line.level == Level::Yellow)
    );
}

#[test]
fn reports_unreadable_file() {
    let mut scratch = Scratch::new();
    assert!(
        matches!(scratch.file("absent.eml".into()), Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound)
    );
    assert!(
        matches!(scratch.file(scratch.0.data_dir.clone()), Err(Error::Io(error)) if error.kind() == io::ErrorKind::InvalidInput)
    );
}

#[test]
fn reports_unparseable_message() {
    let mut scratch = Scratch::new();
    assert!(matches!(scratch.parse(b"\rbroken"), Err(Error::Parse(_))));
    assert!(matches!(scratch.parse(b""), Err(Error::EmptyMessage)));
}

#[test]
fn stops_before_opening_a_file() {
    let mut scratch = Scratch::new();
    scratch.0.stop_after_emits = Some(0);
    assert!(matches!(
        scratch.file("absent.eml".into()),
        Err(Error::Stopped)
    ));
}

#[test]
fn cleans_only_old_temp_files_and_reads_fresh_with_the_same_id() {
    let mut scratch = Scratch::new();
    let source = scratch.0.data_dir.join("message.eml");
    let old = scratch.0.data_dir.join(".message.eml.tmp-old");
    let young = scratch.0.data_dir.join(".message.eml.tmp-young");
    let unrelated = scratch.0.data_dir.join("message.eml.tmp-other");
    let target_dir = scratch.0.data_dir.join(".folder.tmp-old");
    let old_time = FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(3601));
    for path in [&source, &old, &unrelated] {
        let file = File::create(path).unwrap();
        file.set_times(old_time).unwrap();
    }
    fs::create_dir(&target_dir).unwrap();
    File::open(&target_dir)
        .unwrap()
        .set_times(old_time)
        .unwrap();
    fs::write(&young, b"young").unwrap();
    fs::write(&source, b"Subject: First\n\nFirst").unwrap();

    assert_eq!(scratch.file("message.eml".into()).unwrap().body, "First");
    assert!(!old.exists());
    assert!(young.exists() && unrelated.exists() && target_dir.exists());
    assert_eq!(scratch.0.logs.len(), 1);
    assert_eq!(scratch.0.logs[0].level, Level::Info);

    let replacement = b"Subject: Second\n\nSecond";
    fs::write(&source, replacement).unwrap();
    assert_eq!(scratch.file(source.clone()).unwrap().body, "Second");
    assert_eq!(fs::read(source).unwrap(), replacement);
    assert!(!scratch.0.data_dir.join("jobs").exists());
}

#[test]
fn preserves_the_input_even_if_its_name_matches_the_temp_pattern() {
    let mut scratch = Scratch::new();
    let source = scratch.0.data_dir.join(".message.eml.tmp-input");
    let alias = scratch.0.data_dir.join("input.eml");
    let bytes = b"\nOriginal";
    fs::write(&source, bytes).unwrap();
    File::open(&source)
        .unwrap()
        .set_times(FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(3601)))
        .unwrap();
    std::os::unix::fs::symlink(&source, &alias).unwrap();

    assert_eq!(scratch.file(alias).unwrap().body, "Original");
    assert_eq!(fs::read(source).unwrap(), bytes);
    assert!(scratch.0.logs.is_empty());
}
