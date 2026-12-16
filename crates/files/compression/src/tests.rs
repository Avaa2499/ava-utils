use super::*;
use au_core::TestCtx;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::time::SystemTime;

struct Scratch {
    dir: tempfile::TempDir,
    ctx: TestCtx<Response>,
}

impl Scratch {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let ctx = TestCtx::new(dir.path().join("data"));
        Self { dir, ctx }
    }

    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    fn pack(&mut self, format: Format, files: Vec<PathBuf>) -> Response {
        run(Request::Pack { format, files }, &mut self.ctx).unwrap()
    }

    fn list(&mut self, archive: PathBuf) -> Vec<Entry> {
        let Response::Listed { entries } = run(Request::List { archive }, &mut self.ctx).unwrap()
        else {
            panic!("expected entries");
        };
        entries
    }

    fn output_count(&self) -> usize {
        fs::read_dir(self.ctx.data_dir.join("output"))
            .unwrap()
            .count()
    }
}

fn round_trip(format: Format) {
    let mut scratch = Scratch::new();
    let bytes = vec![b'a'; 160_000];
    let input = scratch.write("name.txt", &bytes);
    let empty = scratch.write("empty.txt", b"");
    let mut files = vec![input.clone()];
    if format != Format::Zst {
        files.push(empty);
    }
    let Response::Packed { archive, skipped } = scratch.pack(format, files) else {
        panic!("expected archive");
    };
    assert!(skipped.is_empty());
    assert!(archive.starts_with(scratch.ctx.data_dir.join("output")));
    let entries = scratch.list(archive.clone());
    let name = if format == Format::Zst {
        archive.file_stem().unwrap().to_str().unwrap()
    } else {
        "name.txt"
    };
    assert_eq!(
        entries[0],
        Entry {
            name: name.into(),
            size: 160_000,
            kind: EntryKind::File
        }
    );
    if format != Format::Zst {
        assert_eq!(entries[1].size, 0);
    }
    scratch.ctx.job_id = "unpack".into();
    let Response::Unpacked { folder, skipped } = run(
        Request::Unpack {
            archive: archive.clone(),
        },
        &mut scratch.ctx,
    )
    .unwrap() else {
        panic!("expected folder");
    };
    assert!(skipped.is_empty());
    assert_eq!(fs::read(folder.join(name)).unwrap(), bytes);
    if format != Format::Zst {
        assert_eq!(fs::read(folder.join("empty.txt")).unwrap(), b"");
    }
    assert_eq!(fs::read(input).unwrap(), bytes);
    assert!(archive.exists());
    assert!(scratch.ctx.progress_calls > 6);
}

#[test]
fn zip_round_trip() {
    round_trip(Format::Zip);
}

#[test]
fn tar_round_trip() {
    round_trip(Format::Tar);
}

#[test]
fn tar_gzip_round_trip() {
    round_trip(Format::TarGz);
}

#[test]
fn seven_zip_round_trip() {
    round_trip(Format::SevenZip);
}

#[test]
fn zst_round_trip() {
    round_trip(Format::Zst);
}

#[test]
fn empty_zst_round_trip() {
    let mut scratch = Scratch::new();
    let input = scratch.write("empty", b"");
    let Response::Packed { archive, .. } = scratch.pack(Format::Zst, vec![input]) else {
        panic!("expected archive");
    };
    assert_eq!(scratch.list(archive)[0].size, 0);
}

#[test]
fn write_jobs_replay_after_inputs_disappear_and_list_reads_fresh() {
    let mut scratch = Scratch::new();
    let input = scratch.write("file", b"contents");
    let packed = scratch.pack(Format::Zip, vec![input.clone()]);
    fs::remove_file(&input).unwrap();
    assert_eq!(scratch.pack(Format::Zip, vec![input]), packed);
    let Response::Packed { archive, .. } = packed else {
        panic!("expected archive")
    };
    assert_eq!(scratch.list(archive.clone()).len(), 1);
    scratch.ctx.job_id = "unpack".into();
    let unpack = || Request::Unpack {
        archive: archive.clone(),
    };
    let unpacked = run(unpack(), &mut scratch.ctx).unwrap();
    fs::remove_file(&archive).unwrap();
    assert_eq!(run(unpack(), &mut scratch.ctx).unwrap(), unpacked);
    assert_eq!(scratch.output_count(), 1);
    assert!(matches!(
        run(Request::List { archive }, &mut scratch.ctx),
        Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound
    ));
}

#[test]
fn expiry_and_temp_cleanup() {
    let mut scratch = Scratch::new();
    let input = scratch.write("input", b"x");
    let first = scratch.pack(Format::Zip, vec![input.clone()]);
    let data = scratch.ctx.data_dir.clone();
    let old = SystemTime::now() - Duration::from_secs(3_601);
    for name in [
        ".root.tmp-old",
        "output/.archive.tmp-old",
        "jobs/.record.tmp-old",
        "jobs/job-6a6f622d31",
    ] {
        let file = File::create(data.join(name)).unwrap();
        file.set_modified(old).unwrap();
    }
    fs::write(data.join("output/.archive.tmp-new"), b"").unwrap();
    scratch
        .ctx
        .settings
        .insert("job_memory_days".into(), "0".into());
    let second = scratch.pack(Format::Zip, vec![input]);
    assert_ne!(first, second);
    assert!(data.join("output/.archive.tmp-new").exists());
    for name in [
        ".root.tmp-old",
        "output/.archive.tmp-old",
        "jobs/.record.tmp-old",
    ] {
        assert!(!data.join(name).exists(), "{name}");
    }
    assert_eq!(
        scratch
            .ctx
            .logs
            .iter()
            .filter(|line| {
                line.level == Level::Info && line.message.starts_with("Removed old temp")
            })
            .count(),
        3
    );
}

#[test]
fn bad_job_memory_setting() {
    let mut scratch = Scratch::new();
    for value in ["bad", "-1", "18446744073709551615"] {
        scratch
            .ctx
            .settings
            .insert("job_memory_days".into(), value.into());
        assert!(
            matches!(run(Request::List { archive: "file.zip".into() }, &mut scratch.ctx),
            Err(Error::InvalidSetting("job_memory_days", found)) if found == value)
        );
    }
}

#[test]
fn bad_formats_and_bad_archive() {
    let mut scratch = Scratch::new();
    let bad = scratch.write("bad.zip", b"this is no zip");
    assert!(matches!(
        run(Request::List { archive: bad }, &mut scratch.ctx),
        Err(Error::Archive(_))
    ));
    let no_extension = scratch.write("plain", b"");
    assert!(matches!(
        run(
            Request::List {
                archive: no_extension
            },
            &mut scratch.ctx
        ),
        Err(Error::Format(_))
    ));
}

#[test]
fn bad_pack_inputs_and_stop_leave_no_output() {
    let mut scratch = Scratch::new();
    for (format, files) in [
        (Format::Zip, vec![]),
        (Format::Zip, vec!["absent".into()]),
        (Format::Zst, vec!["a".into(), "b".into()]),
    ] {
        assert!(matches!(
            run(Request::Pack { format, files }, &mut scratch.ctx),
            Err(Error::InvalidInput(_))
        ));
    }
    scratch.ctx.stop_after_emits = Some(0);
    let input = scratch.write("file", b"x");
    assert!(matches!(
        run(
            Request::Pack {
                format: Format::Zip,
                files: vec![input]
            },
            &mut scratch.ctx
        ),
        Err(Error::Stopped)
    ));
    assert_eq!(scratch.output_count(), 0);
}

#[test]
fn pack_reports_missing_and_duplicate_inputs() {
    let mut scratch = Scratch::new();
    let input = scratch.write("file", b"x");
    let missing = scratch.dir.path().join("missing");
    let Response::Packed { archive, skipped } = scratch.pack(
        Format::Tar,
        vec![input.clone(), input.clone(), missing.clone()],
    ) else {
        panic!("expected archive")
    };
    assert_eq!(skipped.len(), 2);
    assert_eq!(skipped[0].path, input);
    assert_eq!(skipped[1].path, missing);
    assert_eq!(scratch.list(archive).len(), 1);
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
fn unpack_refuses_traversal_even_after_a_good_entry() {
    let mut scratch = Scratch::new();
    let archive = scratch.dir.path().join("escape.zip");
    let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
    for name in ["good", "../escaped"] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"x").unwrap();
    }
    zip.finish().unwrap();
    assert!(matches!(run(Request::Unpack { archive }, &mut scratch.ctx),
        Err(Error::UnsafeEntry(name)) if name == "../escaped"));
    assert_eq!(scratch.output_count(), 0);
    assert!(!scratch.ctx.data_dir.join("output/escaped").exists());
}

fn lying_zip(path: &Path, data: &[u8], declared: u64) {
    let mut writer = zip::ZipWriter::new(File::create(path).unwrap());
    writer
        .start_file("bomb", zip::write::SimpleFileOptions::default())
        .unwrap();
    writer.write_all(data).unwrap();
    writer.finish().unwrap();

    // The writer records the true size. Overwrite the uncompressed size in the
    // central directory so the member header lies.
    let mut file = File::options().read(true).write(true).open(path).unwrap();
    let end = file.metadata().unwrap().len() - 22;
    file.seek(SeekFrom::Start(end)).unwrap();
    let mut eocd = [0; 22];
    file.read_exact(&mut eocd).unwrap();
    assert_eq!(
        u32::from_le_bytes(eocd[0..4].try_into().unwrap()),
        0x0605_4b50
    );
    let central = u64::from(u32::from_le_bytes(eocd[16..20].try_into().unwrap()));
    file.seek(SeekFrom::Start(central + 24)).unwrap();
    file.write_all(&(declared as u32).to_le_bytes()).unwrap();
}

#[test]
fn zip_member_that_lies_about_its_size_is_refused() {
    let mut scratch = Scratch::new();
    let archive = scratch.dir.path().join("bomb.zip");
    lying_zip(&archive, &vec![b'a'; 100_000], 16);
    assert!(matches!(
        run(Request::Unpack { archive }, &mut scratch.ctx),
        Err(Error::Archive(reason)) if reason == "entry size does not match its header"
    ));
    assert_eq!(scratch.output_count(), 0);
}

#[test]
fn min_free_setting_stops_unpack_and_rejects_bad_values() {
    let mut scratch = Scratch::new();
    let archive = scratch.dir.path().join("small.zip");
    let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
    zip.start_file("file", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"x").unwrap();
    zip.finish().unwrap();

    scratch
        .ctx
        .settings
        .insert("min_free_mib".into(), "1000000000".into());
    assert!(matches!(
        run(
            Request::Unpack {
                archive: archive.clone()
            },
            &mut scratch.ctx
        ),
        Err(Error::LowSpace(1000000000))
    ));
    assert_eq!(scratch.output_count(), 0);

    scratch
        .ctx
        .settings
        .insert("min_free_mib".into(), "abc".into());
    assert!(matches!(
        run(Request::Unpack { archive }, &mut scratch.ctx),
        Err(Error::InvalidSetting("min_free_mib", value)) if value == "abc"
    ));
}

#[test]
fn unpack_creates_nested_files_and_skips_links() {
    let mut scratch = Scratch::new();
    let archive = scratch.dir.path().join("links.tar");
    let mut builder = tar::Builder::new(File::create(&archive).unwrap());
    let mut header = tar::Header::new_gnu();
    header.set_size(0);
    header.set_entry_type(tar::EntryType::Symlink);
    builder
        .append_link(&mut header, "link", "../../outside")
        .unwrap();
    let mut header = tar::Header::new_gnu();
    header.set_size(1);
    builder
        .append_data(&mut header, "./a/b", &b"x"[..])
        .unwrap();
    builder.finish().unwrap();
    let Response::Unpacked { folder, skipped } =
        run(Request::Unpack { archive }, &mut scratch.ctx).unwrap()
    else {
        panic!("expected folder")
    };
    assert!(!folder.join("link").is_symlink());
    assert_eq!(skipped[0].path, Path::new("link"));
    assert_eq!(fs::read(folder.join("a/b")).unwrap(), b"x");
    assert!(
        scratch
            .ctx
            .logs
            .iter()
            .any(|line| line.level == Level::Yellow)
    );
}

#[test]
fn pending_job_recovers_after_publish() {
    let mut scratch = Scratch::new();
    let input = scratch.write("file", b"x");
    let packed = scratch.pack(Format::Zip, vec![input.clone()]);
    let Response::Packed { archive, .. } = &packed else {
        panic!("expected archive")
    };
    let metadata = archive.metadata().unwrap();
    let jobs = scratch.ctx.data_dir.join("jobs");
    fs::remove_file(jobs.join("job-6a6f622d31")).unwrap();
    fs::write(
        jobs.join(".pending"),
        serde_json::to_vec(&serde_json::json!({
            "key": "job-6a6f622d31",
            "stage": ".archive.tmp-test",
            "device": metadata.dev(),
            "inode": metadata.ino(),
            "reply": packed,
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(scratch.pack(Format::Zip, vec![input]), packed);
    assert_eq!(scratch.output_count(), 1);
    assert!(!jobs.join(".pending").exists());
}

#[test]
fn corrupt_job_record_prevents_a_second_write() {
    let mut scratch = Scratch::new();
    let input = scratch.write("file", b"x");
    scratch.pack(Format::Zip, vec![input.clone()]);
    fs::write(
        scratch.ctx.data_dir.join("jobs/job-6a6f622d31"),
        b"bad record",
    )
    .unwrap();
    assert!(matches!(
        run(
            Request::Pack {
                format: Format::Zip,
                files: vec![input]
            },
            &mut scratch.ctx
        ),
        Err(Error::JobRecord(_))
    ));
    assert_eq!(scratch.output_count(), 1);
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
    let mut scratch = Scratch::new();
    let input = scratch.write("file", b"x");
    let jobs = scratch.ctx.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();

    fs::write(jobs.join(".pending"), b"not a journal").unwrap();
    let first = scratch.pack(Format::Zip, vec![input.clone()]);
    assert!(!jobs.join(".pending").exists());
    let failed = failed_journals(&jobs);
    assert_eq!(failed.len(), 1);
    assert_eq!(fs::read(&failed[0]).unwrap(), b"not a journal");
    assert!(scratch.ctx.logs.iter().any(|line| line.level == Level::Red));

    fs::write(jobs.join(".pending"), b"broken again").unwrap();
    assert_eq!(scratch.pack(Format::Zip, vec![input]), first);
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
    let input = scratch.write("file", b"x");
    let jobs = scratch.ctx.data_dir.join("jobs");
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
    assert!(matches!(
        run(
            Request::Pack {
                format: Format::Zip,
                files: vec![input]
            },
            &mut scratch.ctx
        ),
        Err(Error::Io(_))
    ));
    let mut permissions = fs::metadata(&pending).unwrap().permissions();
    permissions.set_mode(0o600);
    fs::set_permissions(&pending, permissions).unwrap();
    assert_eq!(fs::read(&pending).unwrap(), b"not a journal");
}

#[test]
fn keeps_a_temp_file_named_by_a_failed_journal() {
    let mut scratch = Scratch::new();
    let input = scratch.write("file", b"x");
    scratch.pack(Format::Zip, vec![input.clone()]);
    let data = scratch.ctx.data_dir.canonicalize().unwrap();
    let jobs = data.join("jobs");
    let output = data.join("output");
    let temp = output.join(".archive.tmp-kept");
    fs::write(&temp, b"staged").unwrap();
    File::options()
        .write(true)
        .open(&temp)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3_601))
        .unwrap();
    let record = serde_json::json!({
        "key": "job-6a6f622d31",
        "stage": ".archive.tmp-kept",
        "device": 0,
        "inode": 0,
        "reply": Response::Packed {
            archive: output.join("archive-kept.zip"),
            skipped: vec![],
        },
    });
    fs::write(
        jobs.join(".pending.failed-1"),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();

    scratch.pack(Format::Zip, vec![input]);
    assert!(temp.is_file());
}

#[test]
fn stopping_does_not_wait_for_a_held_lock() {
    let mut scratch = Scratch::new();
    let jobs = scratch.ctx.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let held = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(jobs.join(".lock"))
        .unwrap();
    held.lock().unwrap();
    scratch.ctx.stop_after_emits = Some(0);
    let input = scratch.write("file", b"x");
    let start = std::time::Instant::now();
    assert!(matches!(
        run(
            Request::Pack {
                format: Format::Zip,
                files: vec![input]
            },
            &mut scratch.ctx
        ),
        Err(Error::Stopped)
    ));
    assert!(start.elapsed() < Duration::from_secs(2));
    held.unlock().unwrap();
}
