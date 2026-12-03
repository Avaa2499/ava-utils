use super::*;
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
    fn file(&self, name: &str, content: &str) -> PathBuf {
        let p = self.0.join(name);
        fs::write(&p, content).unwrap();
        p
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

#[test]
fn reads_all_contacts_and_reports_broken_one() {
    let t = TempDir::new("all");
    let p = t.file("c.vcf", SAMPLE);
    let (contacts, problems) = all_contacts(&p).unwrap();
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
}

#[test]
fn missing_file_has_no_contacts() {
    let t = TempDir::new("missing");
    let (c, p) = all_contacts(&t.0.join("none.vcf")).unwrap();
    assert!(c.is_empty() && p.is_empty());
}

#[test]
fn find_by_name_email_or_phone() {
    let t = TempDir::new("find");
    let p = t.file("c.vcf", SAMPLE);
    let names =
        |q: &str| -> Vec<String> { find(&p, q).unwrap().0.into_iter().map(|c| c.name).collect() };
    assert_eq!(names("ada"), ["Ada Lovelace"]);
    assert_eq!(names("GRACE@"), ["Grace Hopper"]);
    assert_eq!(names("5550102"), ["Mr Charles Babbage"]);
    assert_eq!(names("7946-0001"), ["Ada Lovelace"]);
    assert!(names("zzz").is_empty());
    assert!(names("55").is_empty(), "too few digits to match phones");
    assert_eq!(names("").len(), 3);
}
