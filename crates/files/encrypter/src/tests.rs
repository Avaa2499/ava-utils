use super::*;
use au_core::TestCtx;
use sha2::{Digest, Sha256};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::time::SystemTime;

fn scratch() -> (tempfile::TempDir, TestCtx<Response>, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let ctx = TestCtx::new(temp.path().join("data"));
    let source = temp.path().join("source");
    fs::write(&source, b"test data").unwrap();
    (temp, ctx, source)
}

fn encrypt(file: &Path) -> Request {
    Request::Encrypt {
        file: file.into(),
        passphrase: "test passphrase".into(),
    }
}

fn decrypt(file: &Path, passphrase: &str) -> Request {
    Request::Decrypt {
        file: file.into(),
        passphrase: passphrase.into(),
    }
}

fn age_file(file: &Path, age_seconds: u64) {
    File::options()
        .write(true)
        .open(file)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(age_seconds))
        .unwrap();
}

fn job_record(ctx: &TestCtx<Response>) -> PathBuf {
    let key = format!("job-{:x}", Sha256::digest(ctx.job_id.as_bytes()));
    ctx.data_dir.join("jobs").join(key)
}

#[test]
fn round_trip_keeps_both_inputs_and_replays_both_commands() {
    let (_temp, mut ctx, source) = scratch();
    let bytes = vec![0x91; 140_000];
    fs::write(&source, &bytes).unwrap();
    let encrypted = run(encrypt(&source), &mut ctx).unwrap();
    let ciphertext = fs::read(&encrypted.file).unwrap();
    assert!(ciphertext.starts_with(b"age-encryption.org/v1\n"));
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert!(ctx.progress_calls >= 4);
    assert!(ctx.logs.iter().any(|line| {
        line.level == Level::Info && line.message.contains("Losing the passphrase")
    }));
    fs::write(&source, b"changed").unwrap();
    let replay = run(encrypt(&source), &mut ctx).unwrap();
    assert_eq!(replay, encrypted);
    assert_eq!(fs::read(&replay.file).unwrap(), ciphertext);

    ctx.job_id = "decrypt".into();
    let plain = run(decrypt(&encrypted.file, "test passphrase"), &mut ctx).unwrap();
    assert_eq!(fs::read(&plain.file).unwrap(), bytes);
    assert_eq!(fs::read(&encrypted.file).unwrap(), ciphertext);
    assert_eq!(fs::metadata(&plain.file).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        run(decrypt(&encrypted.file, "different passphrase"), &mut ctx).unwrap(),
        plain
    );
    assert_eq!(
        fs::read_dir(ctx.data_dir.join("output")).unwrap().count(),
        2
    );
}

#[test]
fn bad_passphrase_and_tampering_leave_no_plaintext() {
    let (temp, mut ctx, source) = scratch();
    fs::write(&source, vec![0x72; 140_000]).unwrap();
    let encrypted = run(encrypt(&source), &mut ctx).unwrap();
    ctx.job_id = "decrypt".into();
    assert!(matches!(
        run(decrypt(&encrypted.file, "wrong"), &mut ctx),
        Err(Error::Decrypt(_))
    ));

    let damaged = temp.path().join("damaged.age");
    let ciphertext = fs::read(&encrypted.file).unwrap();
    let mut changed = ciphertext.clone();
    *changed.last_mut().unwrap() ^= 1;
    let mut appended = ciphertext.clone();
    appended.push(1);
    for bytes in [&changed, &appended, &ciphertext[..ciphertext.len() - 1]] {
        fs::write(&damaged, bytes).unwrap();
        assert!(run(decrypt(&damaged, "test passphrase"), &mut ctx).is_err());
        assert_eq!(fs::read(&damaged).unwrap(), bytes);
        assert!(!job_record(&ctx).exists());
        assert_eq!(
            fs::read_dir(ctx.data_dir.join("output")).unwrap().count(),
            1
        );
    }
}

#[test]
fn reports_invalid_requests_and_settings() {
    let (temp, mut ctx, source) = scratch();
    let empty = Request::Encrypt {
        file: source.clone(),
        passphrase: "".into(),
    };
    assert!(matches!(run(empty, &mut ctx), Err(Error::EmptyPassphrase)));
    assert!(matches!(
        run(encrypt(temp.path()), &mut ctx),
        Err(Error::NotAFile(_))
    ));
    assert!(matches!(
        run(encrypt(&temp.path().join("missing")), &mut ctx),
        Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound
    ));
    assert_eq!(ctx.logs.last().unwrap().level, Level::Yellow);
    for value in ["many", "-1", "18446744073709551615"] {
        ctx.settings.insert("job_memory_days".into(), value.into());
        assert!(matches!(
            run(encrypt(&source), &mut ctx),
            Err(Error::InvalidRetention(found)) if found == value
        ));
    }
}

#[test]
fn stops_and_rejects_an_invalid_record() {
    let (_temp, mut ctx, source) = scratch();
    ctx.stop_after_emits = Some(0);
    assert!(matches!(
        run(encrypt(&source), &mut ctx),
        Err(Error::Stopped)
    ));
    ctx.stop_after_emits = None;
    fs::write(job_record(&ctx), b"broken reply").unwrap();
    assert!(matches!(
        run(encrypt(&source), &mut ctx),
        Err(Error::InvalidRecord(_))
    ));
    assert_eq!(
        fs::read_dir(ctx.data_dir.join("output")).unwrap().count(),
        0
    );
}

#[test]
fn cleans_old_temps_and_prunes_expired_replies() {
    let (_temp, mut ctx, source) = scratch();
    let first = run(encrypt(&source), &mut ctx).unwrap();
    let record = job_record(&ctx);
    age_file(&record, 86_401);
    assert_eq!(run(encrypt(&source), &mut ctx).unwrap(), first);

    for folder in [
        ctx.data_dir.clone(),
        ctx.data_dir.join("jobs"),
        ctx.data_dir.join("output"),
    ] {
        let old = folder.join(".output.tmp-old");
        fs::write(&old, b"partial").unwrap();
        age_file(&old, 3601);
        fs::write(folder.join(".output.tmp-new"), b"recent").unwrap();
    }
    ctx.settings.insert("job_memory_days".into(), "1".into());
    fs::write(&source, b"new input").unwrap();
    let next = run(encrypt(&source), &mut ctx).unwrap();
    assert_ne!(first, next);
    assert!(first.file.is_file());
    for folder in [
        ctx.data_dir.clone(),
        ctx.data_dir.join("jobs"),
        ctx.data_dir.join("output"),
    ] {
        assert!(!folder.join(".output.tmp-old").exists());
        assert!(folder.join(".output.tmp-new").is_file());
    }
    assert_eq!(
        ctx.logs
            .iter()
            .filter(|line| {
                line.level == Level::Info && line.message.contains("Removed old temp")
            })
            .count(),
        3
    );
}

#[test]
fn recovers_a_published_output_before_the_reply_was_saved() {
    let (_temp, mut ctx, source) = scratch();
    let result = run(encrypt(&source), &mut ctx).unwrap();
    let record = job_record(&ctx);
    let metadata = fs::metadata(&result.file).unwrap();
    let pending = serde_json::json!({
        "key": record.file_name().unwrap().to_str().unwrap(),
        "response": result,
        "device": metadata.dev(),
        "inode": metadata.ino(),
    });
    let pending_path = ctx.data_dir.join("jobs/.pending");
    fs::write(&pending_path, serde_json::to_vec(&pending).unwrap()).unwrap();
    fs::remove_file(&record).unwrap();
    fs::remove_file(&source).unwrap();
    assert_eq!(run(encrypt(&source), &mut ctx).unwrap(), result);
    assert!(record.is_file());
    assert!(!pending_path.exists());
    assert_eq!(
        fs::read_dir(ctx.data_dir.join("output")).unwrap().count(),
        1
    );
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
    let (_temp, mut ctx, source) = scratch();
    let jobs = ctx.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();

    fs::write(jobs.join(".pending"), b"not a journal").unwrap();
    let first = run(encrypt(&source), &mut ctx).unwrap();
    assert!(!jobs.join(".pending").exists());
    let failed = failed_journals(&jobs);
    assert_eq!(failed.len(), 1);
    assert_eq!(fs::read(&failed[0]).unwrap(), b"not a journal");
    assert!(ctx.logs.iter().any(|line| line.level == Level::Red));

    fs::write(jobs.join(".pending"), b"broken again").unwrap();
    assert_eq!(run(encrypt(&source), &mut ctx).unwrap(), first);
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
    let (_temp, mut ctx, source) = scratch();
    let jobs = ctx.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let pending = jobs.join(".pending");
    fs::write(&pending, b"not a journal").unwrap();
    let mut permissions = fs::metadata(&pending).unwrap().permissions();
    permissions.set_mode(0o000);
    fs::set_permissions(&pending, permissions).unwrap();
    if fs::read(&pending).is_ok() {
        // Root ignores the mode; skip.
        let mut permissions = fs::metadata(&pending).unwrap().permissions();
        permissions.set_mode(0o600);
        fs::set_permissions(&pending, permissions).unwrap();
        return;
    }
    assert!(matches!(run(encrypt(&source), &mut ctx), Err(Error::Io(_))));
    let mut permissions = fs::metadata(&pending).unwrap().permissions();
    permissions.set_mode(0o600);
    fs::set_permissions(&pending, permissions).unwrap();
    assert_eq!(fs::read(&pending).unwrap(), b"not a journal");
}

#[test]
fn keeps_a_temp_file_named_by_a_failed_journal() {
    let (_temp, mut ctx, source) = scratch();
    run(encrypt(&source), &mut ctx).unwrap();
    let data = ctx.data_dir.canonicalize().unwrap();
    let jobs = data.join("jobs");
    let output = data.join("output");
    let temp = output.join(".kept.tmp-1");
    fs::write(&temp, b"staged").unwrap();
    age_file(&temp, 3601);
    let metadata = fs::metadata(&temp).unwrap();
    let key = format!("job-{}", "0".repeat(64));
    let record = serde_json::json!({
        "key": key,
        "response": Response { file: output.join(format!("{key}-0.age")) },
        "device": metadata.dev(),
        "inode": metadata.ino(),
    });
    fs::write(
        jobs.join(".pending.failed-1"),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();

    ctx.job_id = "second".into();
    run(encrypt(&source), &mut ctx).unwrap();
    assert!(temp.is_file());
}

#[test]
fn stopping_does_not_wait_for_a_held_lock() {
    let (_temp, mut ctx, source) = scratch();
    let jobs = ctx.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let held = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(jobs.join(".lock"))
        .unwrap();
    held.lock().unwrap();
    ctx.stop_after_emits = Some(0);
    let start = std::time::Instant::now();
    assert!(matches!(
        run(encrypt(&source), &mut ctx),
        Err(Error::Stopped)
    ));
    assert!(start.elapsed() < Duration::from_secs(2));
    held.unlock().unwrap();
}
