use super::*;
use au_core::TestCtx;

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("au-attachments-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(TestCtx::new(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn save(
        &mut self,
        message_id: &str,
        inputs: &[(Option<&str>, &[u8])],
    ) -> Result<Response, Error> {
        run(
            Request::Save {
                message_id: message_id.into(),
                attachments: inputs
                    .iter()
                    .map(|(filename, bytes)| Attachment {
                        filename: filename.map(str::to_owned),
                        bytes: bytes.to_vec(),
                    })
                    .collect(),
            },
            &mut self.0,
        )
    }

    fn receipt(&self) -> PathBuf {
        self.0
            .data_dir
            .join("jobs")
            .join(format!("job-{}", digest(&self.0.job_id)))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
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
fn saves_exact_bytes_and_records_the_source_message() {
    let mut scratch = Scratch::new();
    let inputs = [
        (Some("café.txt"), &[0, 255, 3][..]),
        (Some("empty"), &[][..]),
    ];
    let reply = scratch.save("<source@example.invalid>", &inputs).unwrap();
    let folder = reply.files[0].parent().unwrap();
    assert!(folder.starts_with(scratch.0.data_dir.join("messages")));
    assert_eq!(
        fs::read_to_string(folder.join(".message-id")).unwrap(),
        "<source@example.invalid>"
    );
    assert_eq!(reply.files, [folder.join("café.txt"), folder.join("empty")]);
    for (path, (_, bytes)) in reply.files.iter().zip(inputs) {
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
    assert!(reply.warnings.is_empty());
    assert!(!reply.stopped);
    assert!(scratch.0.progress_calls >= 2);
    assert_eq!(scratch.0.logs.last().unwrap().level, Level::Info);
}

#[test]
fn never_overwrites_files_or_symlinks_and_reuses_the_message_folder() {
    let mut scratch = Scratch::new();
    let first = scratch
        .save("message", &[(Some("report.txt"), b"prior")])
        .unwrap();
    let folder = first.files[0].parent().unwrap();
    std::os::unix::fs::symlink("missing", folder.join("report-2.txt")).unwrap();
    scratch.0.job_id = "second".into();
    let second = scratch
        .save(
            "message",
            &[
                (Some("report.txt"), b"new"),
                (Some("report.txt"), b"another"),
            ],
        )
        .unwrap();
    assert_eq!(
        second.files,
        [folder.join("report-3.txt"), folder.join("report-4.txt")]
    );
    assert_eq!(fs::read(&first.files[0]).unwrap(), b"prior");
    assert_eq!(
        fs::read_link(folder.join("report-2.txt")).unwrap(),
        Path::new("missing")
    );
    scratch.0.job_id = "third".into();
    let third = scratch
        .save("other", &[(Some("report.txt"), b"other")])
        .unwrap();
    assert_ne!(third.files[0].parent(), Some(folder));
    assert_eq!(third.files[0].file_name().unwrap(), "report.txt");
}

#[test]
fn uses_safe_names_for_untrusted_labels() {
    let mut scratch = Scratch::new();
    let reply = scratch
        .save(
            "../outside",
            &[
                (Some("../escape"), b"a"),
                (Some("C:\\escape"), b"b"),
                (Some(".message-id"), b"c"),
                (None, b"d"),
            ],
        )
        .unwrap();
    assert_eq!(reply.warnings.len(), 4);
    for (index, path) in reply.files.iter().enumerate() {
        assert_eq!(
            path.file_name().unwrap().to_str().unwrap(),
            format!("attachment-{}", index + 1)
        );
        assert!(path.starts_with(scratch.0.data_dir.join("messages")));
    }
    assert_eq!(
        scratch
            .0
            .logs
            .iter()
            .filter(|line| line.level == Level::Yellow)
            .count(),
        4
    );
}

#[test]
fn replays_the_same_reply_without_resaving() {
    let mut scratch = Scratch::new();
    scratch.0.job_id = "../retry".into();
    let first = scratch.save("message", &[(None, b"old")]).unwrap();
    fs::remove_file(&first.files[0]).unwrap();
    let log_count = scratch.0.logs.len();
    assert_eq!(scratch.save("message", &[(None, b"new")]).unwrap(), first);
    assert!(!first.files[0].exists());
    assert_eq!(scratch.0.logs.len(), log_count);
}

#[test]
fn prunes_old_replies_but_keeps_provenance() {
    let mut scratch = Scratch::new();
    scratch
        .0
        .settings
        .insert("job_memory_days".into(), "2".into());
    let first = scratch.save("first", &[(Some("first"), b"old")]).unwrap();
    let old = scratch.receipt();
    age(&old, 2 * 86_400 + 10);
    scratch.0.job_id = "second".into();
    scratch.save("second", &[]).unwrap();
    let young = scratch.receipt();
    age(&young, 86_400);
    scratch.0.job_id = "third".into();
    scratch.save("third", &[]).unwrap();
    assert!(!old.exists());
    assert!(young.exists());
    assert!(first.files[0].with_file_name(".message-id").is_file());
}

#[test]
fn cleans_only_old_temp_files_and_logs_each_removal() {
    let mut scratch = Scratch::new();
    let first = scratch
        .save("message", &[(Some("file"), b"original")])
        .unwrap();
    let mut young = Vec::new();
    for folder in [
        scratch.0.data_dir.clone(),
        scratch.0.data_dir.join("jobs"),
        first.files[0].parent().unwrap().into(),
    ] {
        let old = folder.join(".file.tmp-old");
        let fresh = folder.join(".file.tmp-fresh");
        fs::write(&old, "").unwrap();
        fs::write(&fresh, "").unwrap();
        age(&old, 3_601);
        young.push((old, fresh));
    }
    scratch.save("message", &[]).unwrap();
    for (old, fresh) in young {
        assert!(!old.exists());
        assert!(fresh.exists());
    }
    assert_eq!(
        scratch
            .0
            .logs
            .iter()
            .filter(|line| line.level == Level::Info && line.message.contains("Removed old temp"))
            .count(),
        3
    );
}

#[test]
fn stops_without_saving_more_attachments() {
    let mut scratch = Scratch::new();
    scratch.0.stop_after_emits = Some(0);
    let reply = scratch.save("message", &[(Some("file"), b"data")]).unwrap();
    assert!(reply.stopped);
    assert!(reply.files.is_empty());
    scratch.0.stop_after_emits = None;
    assert_eq!(
        scratch.save("message", &[(Some("file"), b"data")]).unwrap(),
        reply
    );
}

#[test]
fn stops_quickly_while_another_holder_has_the_lock() {
    let mut scratch = Scratch::new();
    let jobs = scratch.0.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let held = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(jobs.join(".lock"))
        .unwrap();
    held.lock().unwrap();
    scratch.0.stop_after_emits = Some(0);
    let start = std::time::Instant::now();
    assert!(matches!(scratch.save("message", &[]), Err(Error::Stopped)));
    assert!(start.elapsed() < Duration::from_secs(2));
    drop(held);
}

#[test]
fn rejects_invalid_settings_and_message_ids() {
    let mut scratch = Scratch::new();
    for value in ["", "-1", "no", "18446744073709551615"] {
        scratch
            .0
            .settings
            .insert("job_memory_days".into(), value.into());
        assert!(matches!(
            scratch.save("message", &[]),
            Err(Error::InvalidSetting(_))
        ));
    }
    scratch.0.settings.clear();
    for id in ["", "  ", "a\nb"] {
        assert!(matches!(
            scratch.save(id, &[]),
            Err(Error::InvalidMessageId)
        ));
    }
}

#[test]
fn reports_corrupt_records_and_io_failures() {
    let mut scratch = Scratch::new();
    scratch.save("message", &[]).unwrap();
    fs::write(scratch.receipt(), "invalid").unwrap();
    assert!(matches!(
        scratch.save("message", &[]),
        Err(Error::InvalidRecord(_))
    ));
    fs::remove_file(scratch.receipt()).unwrap();
    let lock = scratch.0.data_dir.join("jobs/.lock");
    fs::remove_file(&lock).unwrap();
    fs::create_dir(lock).unwrap();
    assert!(matches!(scratch.save("message", &[]), Err(Error::Io(_))));
}

#[test]
fn recovers_a_job_after_partial_publication() {
    let mut scratch = Scratch::new();
    let seed = scratch
        .save("message", &[(Some("first"), b"first")])
        .unwrap();
    scratch.0.job_id = "interrupted".into();
    let first = seed.files[0].with_file_name("next");
    let second = first.with_file_name("last");
    let temps = [
        first.with_file_name(".next.tmp-crash"),
        first.with_file_name(".last.tmp-crash"),
    ];
    for temp in &temps {
        fs::write(temp, b"retained").unwrap();
        age(temp, 7_200);
    }
    fs::hard_link(&temps[0], &first).unwrap();
    fs::write(&second, b"other writer").unwrap();
    let journal = scratch.0.data_dir.join("jobs/.pending");
    let expected = Response {
        files: vec![first, second.clone()],
        stopped: false,
        warnings: vec![],
    };
    jobs::write(
        &journal,
        &serde_json::json!({
            "receipt": scratch.receipt(),
            "temps": temps,
            "response": expected,
        }),
    )
    .unwrap();

    assert!(matches!(scratch.save("message", &[]), Err(Error::Conflict(path)) if path == second));
    assert_eq!(fs::read(&second).unwrap(), b"other writer");
    fs::remove_file(&second).unwrap();

    assert_eq!(scratch.save("message", &[]).unwrap(), expected);
    for (target, temp) in expected.files.iter().zip(temps) {
        assert_eq!(fs::read(target).unwrap(), b"retained");
        assert!(!temp.exists());
    }
    assert!(!journal.exists());
}
