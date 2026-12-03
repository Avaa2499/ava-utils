use super::*;
use au_core::TestCtx;
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "contacts-test-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    fn ctx(&self) -> TestCtx<Response> {
        TestCtx::new(&self.0)
    }
    /// A context whose default `contacts.vcf` holds `content`.
    fn with(&self, content: &str) -> TestCtx<Response> {
        fs::write(self.vcf(), content).unwrap();
        self.ctx()
    }
    fn vcf(&self) -> PathBuf {
        self.0.join("contacts.vcf")
    }
    fn read(&self) -> String {
        fs::read_to_string(self.vcf()).unwrap()
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const SAMPLE: &str = "BEGIN:VCARD\r
VERSION:3.0\r
UID:ada\r
FN:Ada Lovelace\r
N:Lovelace;Ada;;;\r
EMAIL;TYPE=work:ada@example.org\r
TEL;TYPE=cell:+44 20 7946 0001\r
PHOTO;ENCODING=b;TYPE=JPEG:AAAA\r
X-CUSTOM:keep me\r
END:VCARD\r
BEGIN:VCARD\r
VERSION:2.1\r
N:Babbage;Charles;;Mr;\r
TEL;HOME;VOICE:555-0102\r
END:VCARD\r
BEGIN:VCARD\r
VERSION:3.0\r
UID:broken\r
FN:Never closed\r
BEGIN:VCARD\r
VERSION:3.0\r
UID:grace\r
FN:Grace Hopper\r
item1.EMAIL:grace@example.org\r
EMAIL:amazing\\, grace@example.org\r
END:VCARD\r
";

fn contacts(r: Result<Response, Error>) -> (Vec<Contact>, Vec<Problem>) {
    match r.unwrap() {
        Response::Contacts { contacts, problems } => (contacts, problems),
        other => panic!("expected contacts, got {other:?}"),
    }
}

fn list(ctx: &mut TestCtx<Response>) -> Vec<Contact> {
    contacts(run(Request::List, ctx)).0
}

#[test]
fn lists_all_contacts_and_reports_broken_one() {
    let t = TempDir::new("all");
    let mut ctx = t.with(SAMPLE);
    let (contacts, problems) = contacts(run(Request::List, &mut ctx));
    let names: Vec<_> = contacts.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        ["Ada Lovelace", "Grace Hopper", "Mr Charles Babbage"]
    );
    assert_eq!(contacts[0].emails, ["ada@example.org"]);
    assert_eq!(contacts[0].phones, ["+44 20 7946 0001"]);
    assert_eq!(
        contacts[1].emails,
        ["grace@example.org", "amazing, grace@example.org"]
    );
    assert_eq!(contacts[2].uid, None);
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].line, 16);
    assert_eq!(ctx.progress_calls, 3, "one progress call per card");
    assert!(ctx.logs.iter().any(|l| l.level == Level::Yellow));
}

#[test]
fn stray_lines_outside_cards_are_reported() {
    let t = TempDir::new("stray");
    let mut ctx = t.with(
        "BEGIN:VCARD\nFN:A\nEND:VCARD\nstray\nBEGIN:VCARD\nFN:broken\nBEGIN:VCARD\nFN:B\nEND:VCARD\nX-OUT:side\n",
    );
    let (c, p) = contacts(run(Request::List, &mut ctx));
    assert_eq!(c.len(), 2);
    assert_eq!(c[1].name, "B");
    let lines: Vec<_> = p.iter().map(|p| p.line).collect();
    assert_eq!(lines, [4, 5, 10]);
    assert_eq!(p[2].reason, "line outside any card");
}

#[test]
fn missing_file_has_no_contacts() {
    let t = TempDir::new("missing");
    let mut ctx = t.ctx();
    let (c, p) = contacts(run(Request::List, &mut ctx));
    assert!(c.is_empty() && p.is_empty());
}

#[test]
fn not_utf8_is_an_error() {
    let t = TempDir::new("utf8");
    fs::write(t.vcf(), b"BEGIN:VCARD\r\nFN:\xff\r\nEND:VCARD\r\n").unwrap();
    let mut ctx = t.ctx();
    let err = run(Request::List, &mut ctx).unwrap_err();
    assert!(matches!(err, Error::Io { .. }), "{err}");
}

#[test]
fn find_by_name_email_or_phone() {
    let t = TempDir::new("find");
    let mut ctx = t.with(SAMPLE);
    let mut names = |q: &str| -> Vec<String> {
        let r = run(
            Request::Find {
                query: q.to_string(),
            },
            &mut ctx,
        );
        contacts(r).0.into_iter().map(|c| c.name).collect()
    };
    assert_eq!(names("ada"), ["Ada Lovelace"]);
    assert_eq!(names("GRACE@"), ["Grace Hopper"]);
    assert_eq!(names("5550102"), ["Mr Charles Babbage"]);
    assert_eq!(names("7946-0001"), ["Ada Lovelace"]);
    assert!(names("zzz").is_empty());
    assert!(names("55").is_empty(), "too few digits to match phones");
    assert_eq!(names("").len(), 3);
}

#[test]
fn file_setting_relative_and_absolute() {
    let t = TempDir::new("setting");
    fs::create_dir_all(t.0.join("sub")).unwrap();
    fs::write(t.0.join("sub/other.vcf"), SAMPLE).unwrap();
    let mut ctx = t.ctx().with_setting("file", "sub/other.vcf");
    assert_eq!(list(&mut ctx).len(), 3);

    let abs = TempDir::new("setting-abs");
    let abs_file = abs.0.join("abs.vcf");
    fs::write(&abs_file, SAMPLE).unwrap();
    let mut ctx = t.ctx().with_setting("file", abs_file.to_str().unwrap());
    assert_eq!(list(&mut ctx).len(), 3);
}

#[test]
fn add_appends_a_card_and_keeps_the_rest() {
    let t = TempDir::new("add");
    let mut ctx = t.with(SAMPLE);
    let new = NewContact {
        name: "  Alan; Turing, Jr ".into(),
        emails: vec!["alan@example.org".into()],
        phones: vec!["+44 161 000 0000".into(), "555-0199".into()],
    };
    let Response::Added(added) = run(Request::Add(new), &mut ctx).unwrap() else {
        panic!("expected Added");
    };
    assert_eq!(added.name, "Alan; Turing, Jr");
    let uid = added.uid.clone().unwrap();
    let text = t.read();
    assert!(text.starts_with(SAMPLE), "old bytes kept");
    assert!(text[SAMPLE.len()..].contains("FN:Alan\\; Turing\\, Jr\r\n"));

    let all = list(&mut ctx);
    let found = all.iter().find(|c| c.uid.as_deref() == Some(&uid)).unwrap();
    assert_eq!(found, &added);
    assert!(ctx.logs.iter().any(|l| l.message.contains("added contact")));
}

#[test]
fn add_creates_missing_file_and_adds_newline_before_new_card() {
    let t = TempDir::new("add-new");
    let mut ctx = t.ctx();
    let new = NewContact {
        name: "Solo".into(),
        ..Default::default()
    };
    run(Request::Add(new.clone()), &mut ctx).unwrap();
    assert!(t.read().starts_with("BEGIN:VCARD\r\nVERSION:4.0\r\nUID:"));

    let t = TempDir::new("add-noeol");
    let mut ctx = t.with("BEGIN:VCARD\r\nUID:x\r\nFN:X\r\nEND:VCARD");
    run(Request::Add(new), &mut ctx).unwrap();
    assert!(
        t.read()
            .starts_with("BEGIN:VCARD\r\nUID:x\r\nFN:X\r\nEND:VCARD\r\nBEGIN:VCARD")
    );
    assert_eq!(list(&mut ctx).len(), 2);
}

#[test]
fn add_rejects_bad_input() {
    let t = TempDir::new("add-bad");
    let mut ctx = t.ctx();
    let bad = [
        NewContact {
            name: "  ".into(),
            ..Default::default()
        },
        NewContact {
            name: "A\nB".into(),
            ..Default::default()
        },
        NewContact {
            name: "A".into(),
            emails: vec!["a@b.c\r\nX-EVIL:1".into()],
            ..Default::default()
        },
        NewContact {
            name: "A".into(),
            phones: vec!["".into()],
            ..Default::default()
        },
    ];
    for b in bad {
        let err = run(Request::Add(b), &mut ctx).unwrap_err();
        assert!(matches!(err, Error::BadInput(_)), "{err}");
    }
    assert!(!t.vcf().exists(), "nothing written");
}

#[test]
fn change_rewrites_only_that_card() {
    let t = TempDir::new("change");
    let mut ctx = t.with(SAMPLE);
    let change = ContactChange {
        uid: "ada".into(),
        name: Some("Augusta Ada King".into()),
        emails: Some(vec![
            "countess@example.org".into(),
            "ada@example.com".into(),
        ]),
        phones: None,
    };
    let Response::Changed(c) = run(Request::Change(change), &mut ctx).unwrap() else {
        panic!("expected Changed");
    };
    assert_eq!(c.name, "Augusta Ada King");
    assert_eq!(c.emails, ["countess@example.org", "ada@example.com"]);
    assert_eq!(c.phones, ["+44 20 7946 0001"]);

    let want_card = "BEGIN:VCARD\r
VERSION:3.0\r
UID:ada\r
FN:Augusta Ada King\r
N:Lovelace;Ada;;;\r
EMAIL:countess@example.org\r
EMAIL:ada@example.com\r
TEL;TYPE=cell:+44 20 7946 0001\r
PHOTO;ENCODING=b;TYPE=JPEG:AAAA\r
X-CUSTOM:keep me\r
END:VCARD\r
";
    let old_card_end = SAMPLE.find("END:VCARD\r\n").unwrap() + "END:VCARD\r\n".len();
    assert_eq!(t.read(), format!("{want_card}{}", &SAMPLE[old_card_end..]));
}

#[test]
fn change_adds_missing_property_before_end_and_replaces_grouped_ones() {
    let t = TempDir::new("change-missing");
    let mut ctx = t.with(SAMPLE);
    let change = ContactChange {
        uid: "grace".into(),
        emails: Some(vec![]),
        phones: Some(vec!["555-0200".into()]),
        ..Default::default()
    };
    run(Request::Change(change), &mut ctx).unwrap();
    let text = t.read();
    assert!(text.ends_with("FN:Grace Hopper\r\nTEL:555-0200\r\nEND:VCARD\r\n"));
    assert!(!text.contains("grace@example.org"));
    let grace = list(&mut ctx)
        .into_iter()
        .find(|c| c.name == "Grace Hopper");
    assert_eq!(grace.unwrap().phones, ["555-0200"]);
}

#[test]
fn change_and_delete_unknown_or_duplicate_uid() {
    let t = TempDir::new("unknown");
    let mut ctx = t.with(SAMPLE);
    let err = run(
        Request::Change(ContactChange {
            uid: "nobody".into(),
            ..Default::default()
        }),
        &mut ctx,
    )
    .unwrap_err();
    assert!(matches!(err, Error::NotFound { .. }), "{err}");
    let err = run(
        Request::Delete {
            uid: "broken".into(),
        },
        &mut ctx,
    )
    .unwrap_err();
    assert!(
        matches!(err, Error::NotFound { .. }),
        "broken card is untouched"
    );
    assert_eq!(t.read(), SAMPLE);

    let dup = "BEGIN:VCARD\r\nUID:d\r\nFN:One\r\nEND:VCARD\r\nBEGIN:VCARD\r\nUID:d\r\nFN:Two\r\nEND:VCARD\r\n";
    let mut ctx = t.with(dup);
    let err = run(Request::Delete { uid: "d".into() }, &mut ctx).unwrap_err();
    assert!(matches!(err, Error::DuplicateUid { .. }), "{err}");
    assert_eq!(t.read(), dup);
}

#[test]
fn delete_removes_only_that_card() {
    let t = TempDir::new("delete");
    let mut ctx = t.with(SAMPLE);
    let r = run(Request::Delete { uid: "ada".into() }, &mut ctx).unwrap();
    assert_eq!(r, Response::Deleted { uid: "ada".into() });
    let old_card_end = SAMPLE.find("END:VCARD\r\n").unwrap() + "END:VCARD\r\n".len();
    assert_eq!(t.read(), &SAMPLE[old_card_end..]);
    let names: Vec<_> = list(&mut ctx).into_iter().map(|c| c.name).collect();
    assert_eq!(names, ["Grace Hopper", "Mr Charles Babbage"]);
    assert!(
        ctx.logs
            .iter()
            .any(|l| l.message.contains("deleted contact"))
    );
}

#[test]
fn error_displays_and_has_source() {
    let e = Error::Io {
        path: PathBuf::from("/x.vcf"),
        source: io::Error::other("boom"),
    };
    assert_eq!(e.to_string(), "/x.vcf: boom");
    assert!(std::error::Error::source(&e).is_some());
    assert_eq!(
        Error::NotFound { uid: "u".into() }.to_string(),
        "no contact with UID \"u\""
    );
}
