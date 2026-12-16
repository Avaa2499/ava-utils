use super::*;
use au_core::TestCtx;
use std::fs::{File, FileTimes};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicU64, Ordering};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "contacts-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("{error}"),
            }
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn find(query: &str, ctx: &mut TestCtx<Response>) -> Response {
    run(
        Request::Find {
            query: query.into(),
        },
        ctx,
    )
    .unwrap()
}

fn add(name: &str) -> Request {
    Request::Add {
        name: name.into(),
        emails: vec!["Z@Example.test".into()],
        phones: vec!["+44 (12) 345".into()],
    }
}

fn age(path: &Path, seconds: u64) {
    File::open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(seconds)))
        .unwrap();
}

const EXISTING: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ada\r\nUID:ada\r\nN:Lovelace;Ada;;;\r\nitem1.EMAIL;TYPE=HOME:ada@example.test\r\nitem2.EMAIL:second@example.test\r\nTEL;TYPE=CELL:+44 (123) 456\r\nNOTE:keep this\r\n  note\r\nEND:VCARD\r\n";

#[test]
fn find_matches_names_emails_and_phone_digits() {
    let dir = Scratch::new();
    let mut ctx = TestCtx::new(&dir.0);
    assert_eq!(find("Ada", &mut ctx).outcome, Outcome::Found(vec![]));
    fs::write(dir.0.join("contacts.vcf"), EXISTING).unwrap();
    for query in ["aDA", "EXAMPLE.TEST", "23-4"] {
        let Outcome::Found(cards) = find(query, &mut ctx).outcome else {
            panic!()
        };
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].emails.len(), 2);
    }
    assert_eq!(find("23", &mut ctx).outcome, Outcome::Found(vec![]));
    assert!(ctx.progress_calls > 0);
}

#[test]
fn list_returns_all_contacts_like_empty_find() {
    let dir = Scratch::new();
    let mut ctx = TestCtx::new(&dir.0);
    assert_eq!(
        run(Request::List, &mut ctx).unwrap().outcome,
        Outcome::Found(vec![])
    );
    run(add("zoë"), &mut ctx).unwrap();
    let file = dir.0.join("contacts.vcf");
    let source = format!("{}{}", fs::read_to_string(&file).unwrap(), EXISTING);
    fs::write(&file, &source).unwrap();

    // A list ignores the saved reply for the add, even with the same job ID.
    let listed = run(Request::List, &mut ctx).unwrap();
    assert_eq!(listed, find("", &mut ctx));
    let Outcome::Found(cards) = listed.outcome else {
        panic!("expected contacts");
    };
    assert_eq!(
        cards
            .iter()
            .map(|card| card.name.as_str())
            .collect::<Vec<_>>(),
        ["Ada", "zoë"]
    );
    assert_eq!(fs::read_to_string(file).unwrap(), source);
}

#[test]
fn add_round_trips_and_replays_after_reopen() {
    let dir = Scratch::new();
    let mut ctx = TestCtx::new(&dir.0).with_job_id("../job/1");
    let name = format!("Zoë, \\;\n{}", "é".repeat(70));
    let added = run(add(&name), &mut ctx).unwrap();
    let file = dir.0.join("contacts.vcf");
    let saved = fs::read_to_string(&file).unwrap();
    assert!(saved.split("\r\n").all(|line| line.len() <= 75));
    let mut fresh = TestCtx::new(&dir.0).with_job_id("../job/1");
    assert_eq!(run(add("different name"), &mut fresh).unwrap(), added);
    assert_eq!(fs::read_to_string(file).unwrap(), saved);
    let Outcome::Added(contact) = added.outcome else {
        panic!()
    };
    assert_eq!(contact.name, name);
    assert!(contact.uid.is_some());
    assert_eq!(
        find("zoË", &mut fresh).outcome,
        Outcome::Found(vec![contact])
    );
}

#[test]
fn change_replaces_lists_and_preserves_other_properties() {
    let dir = Scratch::new();
    let mut ctx = TestCtx::new(&dir.0).with_setting("file", "cards/address.vcf");
    let file = dir.0.join("cards/address.vcf");
    fs::create_dir(file.parent().unwrap()).unwrap();
    fs::write(&file, EXISTING).unwrap();
    let change = |name: &str| Request::Change {
        uid: "ada".into(),
        name: Some(name.into()),
        emails: Some(vec![]),
        phones: None,
    };
    let changed = run(change("Adele"), &mut ctx).unwrap();
    let saved = fs::read_to_string(&file).unwrap();
    assert!(saved.contains("NOTE:keep this\r\n  note\r\n"));
    assert!(saved.contains("TEL;TYPE=CELL:+44 (123) 456\r\n"));
    assert!(saved.contains("N:Lovelace;Ada;;;\r\n"));
    assert!(!saved.contains("EMAIL"));
    assert_eq!(run(change("Another name"), &mut ctx).unwrap(), changed);
    assert_eq!(fs::read_to_string(file).unwrap(), saved);
    let Outcome::Changed(contact) = changed.outcome else {
        panic!()
    };
    assert_eq!(
        find("adele", &mut ctx).outcome,
        Outcome::Found(vec![contact])
    );
}

#[test]
fn delete_only_requested_card_and_replays() {
    let dir = Scratch::new();
    let other = Scratch::new();
    let file = other.0.join("address.vcf");
    let keep = "BEGIN:VCARD\nVERSION:4.0\nFN:Grace\nEND:VCARD\n";
    fs::write(&file, format!("{EXISTING}{keep}")).unwrap();
    let mut ctx = TestCtx::new(&dir.0).with_setting("file", file.to_str().unwrap());
    let delete = || Request::Delete { uid: "ada".into() };
    let reply = run(delete(), &mut ctx).unwrap();
    assert_eq!(reply.outcome, Outcome::Deleted("ada".into()));
    assert_eq!(fs::read_to_string(&file).unwrap(), keep);
    assert_eq!(run(delete(), &mut ctx).unwrap(), reply);
    ctx.job_id = "new-delete".into();
    assert!(matches!(run(delete(), &mut ctx), Err(Error::NotFound(uid)) if uid == "ada"));
}

#[test]
fn reads_the_first_card_after_a_byte_order_mark() {
    let dir = Scratch::new();
    let mut ctx = TestCtx::new(&dir.0);
    fs::write(dir.0.join("contacts.vcf"), format!("\u{feff}{EXISTING}")).unwrap();
    let response = find("Ada", &mut ctx);
    let Outcome::Found(cards) = response.outcome else {
        panic!()
    };
    assert_eq!(cards.len(), 1);
    assert!(response.problems.is_empty());
}

#[test]
fn reports_card_problems_and_keeps_their_bytes() {
    let dir = Scratch::new();
    let file = dir.0.join("contacts.vcf");
    let broken = "BEGIN:VCARD\nUID:bad\nEND:VCARD\n";
    fs::write(&file, format!("{broken}{EXISTING}")).unwrap();
    let mut ctx = TestCtx::new(&dir.0);
    let response = find("Ada", &mut ctx);
    assert_eq!(response.problems.len(), 1);
    assert!(ctx.logs.iter().any(|line| line.level == Level::Yellow));
    let added = run(add("Grace"), &mut ctx).unwrap();
    assert_eq!(added.problems, response.problems);
    assert_eq!(run(add("Grace"), &mut ctx).unwrap(), added);
    assert!(fs::read_to_string(file).unwrap().starts_with(broken));
}

#[test]
fn rejects_bad_settings_and_invalid_input() {
    let dir = Scratch::new();
    let mut ctx = TestCtx::new(&dir.0).with_setting("file", "");
    assert!(matches!(
        run(add("Ada"), &mut ctx),
        Err(Error::InvalidSetting { name: "file", .. })
    ));
    ctx.settings.remove("file");
    for bad in ["-1", "lots", "18446744073709551615"] {
        ctx.settings.insert("job_memory_days".into(), bad.into());
        assert!(matches!(
            run(add("Ada"), &mut ctx),
            Err(Error::InvalidSetting {
                name: "job_memory_days",
                ..
            })
        ));
    }
    ctx.settings.clear();
    assert!(matches!(
        run(add(" "), &mut ctx),
        Err(Error::InvalidContact)
    ));
    assert!(!dir.0.join("contacts.vcf").exists());
}

#[test]
fn rejects_duplicate_uids_and_io_errors() {
    let dir = Scratch::new();
    let file = dir.0.join("contacts.vcf");
    let mut ctx = TestCtx::new(&dir.0);
    fs::write(&file, EXISTING.repeat(2)).unwrap();
    assert!(matches!(
        run(Request::Delete { uid: "ada".into() }, &mut ctx),
        Err(Error::AmbiguousUid(_))
    ));
    fs::write(file, [255]).unwrap();
    assert!(matches!(
        run(Request::Find { query: "".into() }, &mut ctx),
        Err(Error::Io(_))
    ));
}

#[test]
fn stops_without_writing() {
    let dir = Scratch::new();
    let mut ctx = TestCtx::new(&dir.0);
    ctx.stop_after_emits = Some(0);
    assert!(matches!(run(add("Ada"), &mut ctx), Err(Error::Stopped)));
    assert!(!dir.0.join("contacts.vcf").exists());
}

#[test]
fn a_held_lock_does_not_block_a_stopped_job() {
    let dir = Scratch::new();
    let jobs = dir.0.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let held = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(jobs.join(".lock"))
        .unwrap();
    held.lock().unwrap();
    let mut ctx = TestCtx::new(&dir.0);
    ctx.stop_after_emits = Some(0);
    let started = std::time::Instant::now();
    assert!(matches!(run(add("Ada"), &mut ctx), Err(Error::Stopped)));
    assert!(started.elapsed() < Duration::from_secs(2));
    held.unlock().unwrap();
}

#[test]
fn cleans_old_temps_and_prunes_jobs_by_setting() {
    let dir = Scratch::new();
    let jobs = dir.0.join("jobs");
    fs::create_dir(&jobs).unwrap();
    let old_book = dir.0.join(".contacts.vcf.tmp-old");
    let old_job = jobs.join(".pending.tmp-old");
    let fresh = jobs.join(".pending.tmp-fresh");
    for path in [&old_book, &old_job, &fresh] {
        fs::write(path, "leftover").unwrap();
    }
    for path in [&old_book, &old_job] {
        age(path, 3601);
    }
    let mut ctx = TestCtx::new(&dir.0).with_setting("job_memory_days", "1");
    let first = run(add("Ada"), &mut ctx).unwrap();
    assert!(!old_book.exists());
    assert!(!old_job.exists());
    assert!(fresh.exists());
    assert_eq!(
        ctx.logs
            .iter()
            .filter(|line| line.level == Level::Info
                && line.message.starts_with("Removed old temp file"))
            .count(),
        2
    );
    age(&jobs.join(jobs::key(&ctx.job_id)), 86_401);
    let second = run(add("Grace"), &mut ctx).unwrap();
    assert_ne!(first, second);
}

fn pending(dir: &Path, renamed: bool) -> PathBuf {
    let target = dir.join("contacts.vcf");
    let temp = dir.join(".contacts.vcf.tmp-crash");
    fs::write(&temp, EXISTING).unwrap();
    let meta = fs::metadata(&temp).unwrap();
    let jobs = dir.join("jobs");
    fs::create_dir(&jobs).unwrap();
    fs::write(
        jobs.join("pending"),
        format!(
            "{}\0{}\0{}\0\0{} {} {} {} {}\0add\0{EXISTING}",
            jobs::key("job-1"),
            target.display(),
            temp.display(),
            meta.dev(),
            meta.ino(),
            meta.size(),
            i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec()),
            i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec())
        ),
    )
    .unwrap();
    if renamed {
        fs::rename(temp, &target).unwrap();
    } else {
        age(&temp, 3601);
    }
    target
}

#[test]
fn recovers_before_or_after_rename_and_replies_once() {
    for renamed in [false, true] {
        let dir = Scratch::new();
        let target = pending(&dir.0, renamed);
        let mut ctx = TestCtx::new(&dir.0);
        let response = run(add("Unexpected"), &mut ctx).unwrap();
        assert!(matches!(response.outcome, Outcome::Added(Contact { name, .. }) if name == "Ada"));
        assert_eq!(fs::read_to_string(target).unwrap(), EXISTING);
        assert!(!dir.0.join("jobs/pending").exists());
    }
}

#[test]
fn an_in_place_edit_fails_the_job_and_keeps_its_content() {
    for body in ["edited!", "a much longer edited book"] {
        let dir = Scratch::new();
        let file = dir.0.join("contacts.vcf");
        fs::write(&file, EXISTING).unwrap();
        let original = jobs::Identity::at(&file).unwrap();
        let mut editor = OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&file)
            .unwrap();
        editor.write_all(body.as_bytes()).unwrap();
        editor
            .set_modified(SystemTime::now() - Duration::from_secs(10))
            .unwrap();
        let mut ctx = TestCtx::new(&dir.0);
        let response = Response {
            outcome: Outcome::Deleted("ada".into()),
            problems: Vec::new(),
        };
        let key = jobs::key("change");
        assert!(matches!(
            jobs::apply(
                &dir.0.join("jobs"),
                &key,
                &file,
                (b"changed".as_slice(), original),
                &response,
                &mut ctx,
            ),
            Err(Error::Conflict(_))
        ));
        assert_eq!(fs::read_to_string(&file).unwrap(), body);
    }
}

#[test]
fn recovers_a_two_field_journal() {
    let dir = Scratch::new();
    let target = dir.0.join("contacts.vcf");
    let temp = dir.0.join(".contacts.vcf.tmp-legacy");
    fs::write(&target, EXISTING).unwrap();
    let staged =
        format!("{EXISTING}BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Grace\r\nUID:grace\r\nEND:VCARD\r\n");
    fs::write(&temp, &staged).unwrap();
    let jobs = dir.0.join("jobs");
    fs::create_dir(&jobs).unwrap();
    let old = format!(
        "{} {}",
        fs::metadata(&target).unwrap().dev(),
        fs::metadata(&target).unwrap().ino()
    );
    let staged_id = format!(
        "{} {}",
        fs::metadata(&temp).unwrap().dev(),
        fs::metadata(&temp).unwrap().ino()
    );
    let reply = format!("add\0{EXISTING}");
    let record = [
        jobs::key("legacy").as_bytes(),
        target.as_os_str().as_bytes(),
        temp.as_os_str().as_bytes(),
        old.as_bytes(),
        staged_id.as_bytes(),
        reply.as_bytes(),
    ]
    .join(&0);
    fs::write(jobs.join("pending"), record).unwrap();

    let mut ctx = TestCtx::new(&dir.0).with_job_id("next");
    run(add("Grace"), &mut ctx).unwrap();
    assert!(!jobs.join("pending").exists());
    assert!(fs::read_to_string(&target).unwrap().starts_with(&staged));
}

#[test]
fn quarantines_a_pending_journal_that_would_replace_another_file() {
    let dir = Scratch::new();
    let target = pending(&dir.0, false);
    fs::write(&target, "another writer").unwrap();
    let mut ctx = TestCtx::new(&dir.0);
    let response = run(add("Ada"), &mut ctx).unwrap();
    assert!(matches!(response.outcome, Outcome::Added(Contact { name, .. }) if name == "Ada"));
    assert!(!dir.0.join("jobs/pending").exists());
    let failed = failed_journals(&dir.0.join("jobs"));
    assert_eq!(failed.len(), 1);
    assert!(ctx.logs.iter().any(|line| line.level == Level::Red));
    assert!(
        fs::read_to_string(target)
            .unwrap()
            .starts_with("another writer")
    );
}

#[test]
fn rejects_a_corrupt_job_record() {
    let dir = Scratch::new();
    let mut ctx = TestCtx::new(&dir.0);
    run(add("Ada"), &mut ctx).unwrap();
    fs::write(dir.0.join("jobs").join(jobs::key(&ctx.job_id)), "damaged").unwrap();
    assert!(matches!(
        run(add("Grace"), &mut ctx),
        Err(Error::InvalidRecord)
    ));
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
    let dir = Scratch::new();
    let jobs = dir.0.join("jobs");
    fs::create_dir(&jobs).unwrap();

    fs::write(jobs.join("pending"), b"not a journal").unwrap();
    let mut ctx = TestCtx::new(&dir.0);
    assert!(matches!(
        run(add("Ada"), &mut ctx).unwrap().outcome,
        Outcome::Added(_)
    ));
    assert!(!jobs.join("pending").exists());
    let failed = failed_journals(&jobs);
    assert_eq!(failed.len(), 1);
    assert_eq!(fs::read(&failed[0]).unwrap(), b"not a journal");
    assert!(ctx.logs.iter().any(|line| line.level == Level::Red));

    fs::write(jobs.join("pending"), b"broken again").unwrap();
    ctx.job_id = "second".into();
    assert!(matches!(
        run(add("Grace"), &mut ctx).unwrap().outcome,
        Outcome::Added(_)
    ));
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
    let dir = Scratch::new();
    let jobs = dir.0.join("jobs");
    fs::create_dir(&jobs).unwrap();
    fs::write(jobs.join("pending"), b"not a journal").unwrap();
    let mut ctx = TestCtx::new(&dir.0);
    let mut permissions = fs::metadata(&jobs).unwrap().permissions();
    permissions.set_mode(0o000);
    fs::set_permissions(&jobs, permissions).unwrap();
    if fs::read(jobs.join("pending")).is_ok() {
        // Root ignores the mode; skip.
        let mut permissions = fs::metadata(&jobs).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&jobs, permissions).unwrap();
        return;
    }
    assert!(matches!(jobs::recover(&jobs, &mut ctx), Err(Error::Io(_))));
    let mut permissions = fs::metadata(&jobs).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&jobs, permissions).unwrap();
    assert_eq!(fs::read(jobs.join("pending")).unwrap(), b"not a journal");
}

#[test]
fn keeps_a_temp_file_named_by_a_failed_journal() {
    let dir = Scratch::new();
    let data = dir.0.canonicalize().unwrap();
    let jobs = data.join("jobs");
    fs::create_dir(&jobs).unwrap();
    let temp = data.join(".contacts.vcf.tmp-kept");
    fs::write(&temp, "staged").unwrap();
    age(&temp, 3601);
    let record = [
        jobs::key("kept").as_bytes(),
        data.join("contacts.vcf").as_os_str().as_bytes(),
        temp.as_os_str().as_bytes(),
        b"",
        b"",
        b"delete\0ada",
    ]
    .join(&0);
    fs::write(jobs.join(".pending.failed-1"), record).unwrap();

    let mut ctx = TestCtx::new(&dir.0);
    run(add("Ada"), &mut ctx).unwrap();
    assert!(temp.is_file());
}
