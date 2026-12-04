use super::*;
use au_core::TestCtx;
use std::time::{Duration, SystemTime};

const BLAKE3_ABC: &str = "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85";
const SHA256_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const MD5_ABC: &str = "900150983cd24fb0d6963f7d28e17f72";

fn setup() -> (tempfile::TempDir, TestCtx<Response>, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let ctx = TestCtx::new(temp.path().join("data"));
    let path = temp.path().join("input");
    fs::write(&path, b"abc").unwrap();
    (temp, ctx, path)
}

fn request(path: &Path, algorithm: Option<Algorithm>) -> Request {
    Request::Hash {
        path: path.into(),
        algorithm,
    }
}

fn expected_hash(algorithm: Algorithm, digest: &str) -> Response {
    Response::Hash {
        algorithm,
        digest: digest.into(),
    }
}

fn record(ctx: &TestCtx<Response>) -> PathBuf {
    fs::read_dir(ctx.data_dir.join("cache"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
}

#[test]
fn hashes_known_vectors_with_default_setting_and_override() {
    let (_temp, mut ctx, path) = setup();

    assert_eq!(
        run(request(&path, None), &mut ctx).unwrap(),
        expected_hash(Algorithm::Blake3, BLAKE3_ABC)
    );
    ctx = ctx.with_setting("algorithm", "sha256");
    assert_eq!(
        run(request(&path, None), &mut ctx).unwrap(),
        expected_hash(Algorithm::Sha256, SHA256_ABC)
    );
    assert_eq!(
        run(request(&path, Some(Algorithm::Md5)), &mut ctx).unwrap(),
        expected_hash(Algorithm::Md5, MD5_ABC)
    );
    assert_eq!(fs::read(&path).unwrap(), b"abc");
}

#[test]
fn verifies_uppercase_match_and_mismatch() {
    let (_temp, mut ctx, path) = setup();
    let verify = |expected: String| Request::Verify {
        path: path.clone(),
        algorithm: Some(Algorithm::Sha256),
        expected,
    };
    assert_eq!(
        run(verify(SHA256_ABC.to_uppercase()), &mut ctx).unwrap(),
        Response::Verified { matches: true }
    );
    assert_eq!(
        run(verify("0".repeat(64)), &mut ctx).unwrap(),
        Response::Verified { matches: false }
    );
    for bad in ["abc".into(), "g".repeat(64)] {
        assert!(matches!(
            run(verify(bad), &mut ctx),
            Err(Error::InvalidExpected(Algorithm::Sha256))
        ));
    }
}

#[test]
fn rejects_invalid_setting() {
    let (_temp, ctx, path) = setup();
    let mut ctx = ctx.with_setting("algorithm", "sha-512");
    assert!(
        matches!(run(request(&path, None), &mut ctx), Err(Error::InvalidAlgorithm(value)) if value == "sha-512")
    );
}

#[test]
fn reuses_persistent_metadata_cache_and_refreshes_under_the_same_job_id() {
    let (_temp, mut ctx, path) = setup();
    fs::write(&path, vec![42; 200_000]).unwrap();
    let first = run(request(&path, None), &mut ctx).unwrap();
    let first_progress = ctx.progress_calls;
    assert!(first_progress >= 5, "reports progress for content chunks");

    let mut ctx = TestCtx::new(ctx.data_dir);
    assert_eq!(run(request(&path, None), &mut ctx).unwrap(), first);
    assert!(
        ctx.progress_calls < first_progress,
        "cache hit skips content chunks"
    );

    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    fs::write(&path, vec![43; 200_000]).unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_ne!(run(request(&path, None), &mut ctx).unwrap(), first);
    assert!(!ctx.data_dir.join("jobs").exists());
}

#[test]
fn repairs_corrupt_cache() {
    let (_temp, mut ctx, path) = setup();
    let original = run(request(&path, None), &mut ctx).unwrap();
    let saved = record(&ctx);
    fs::write(&saved, b"broken").unwrap();
    assert_eq!(run(request(&path, None), &mut ctx).unwrap(), original);
    assert_eq!(ctx.logs.len(), 1);
    assert_eq!(ctx.logs[0].level, Level::Yellow);
    assert!(serde_json::from_slice::<serde_json::Value>(&fs::read(saved).unwrap()).is_ok());
}

#[test]
fn cleans_old_temp_files_and_leaves_recent_files() {
    let (_temp, mut ctx, path) = setup();
    let cache = ctx.data_dir.join("cache");
    fs::create_dir(&cache).unwrap();
    let old_files = [
        ctx.data_dir.join(".old.tmp-root"),
        cache.join(".old.tmp-cache"),
    ];
    for old in &old_files {
        File::create(old)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3601))
            .unwrap();
    }
    let fresh = cache.join(".fresh.tmp-running");
    let directory = cache.join(".dir.tmp-running");
    fs::write(&fresh, b"keep").unwrap();
    fs::create_dir(&directory).unwrap();
    run(request(&path, None), &mut ctx).unwrap();
    assert!(old_files.iter().all(|path| !path.exists()));
    assert!(fresh.is_file());
    assert!(directory.is_dir());
    assert_eq!(ctx.logs.len(), 2);
    assert!(ctx.logs.iter().all(|log| log.level == Level::Info));
}

#[test]
fn reports_missing_and_nonregular_sources() {
    let (temp, mut ctx, _path) = setup();
    assert!(
        matches!(run(request(&temp.path().join("missing"), None), &mut ctx),
        Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound)
    );
    assert!(matches!(
        run(request(temp.path(), None), &mut ctx),
        Err(Error::NotRegularFile(_))
    ));
    assert_eq!(ctx.logs.len(), 2);
    assert!(ctx.logs.iter().all(|log| log.level == Level::Yellow));
}

#[test]
fn rejects_cache_as_a_source() {
    let (_temp, mut ctx, path) = setup();
    run(request(&path, None), &mut ctx).unwrap();
    let saved = record(&ctx);
    assert!(
        matches!(run(request(&saved, None), &mut ctx), Err(Error::OwnCache(path)) if path == saved)
    );
}

#[test]
fn stops_without_saving_a_digest() {
    let (_temp, mut ctx, path) = setup();
    ctx.stop_after_emits = Some(0);
    assert!(matches!(
        run(request(&path, None), &mut ctx),
        Err(Error::Stopped)
    ));
    assert!(!ctx.data_dir.join("cache").exists());
}

#[test]
fn refuses_to_save_a_digest_when_the_source_changes_during_read() {
    let (_temp, mut test, path) = setup();
    // Create the cache directory with the normal entry point, leaving it empty.
    assert!(
        run(
            Request::Verify {
                path: path.clone(),
                algorithm: None,
                expected: String::new(),
            },
            &mut test
        )
        .is_err()
    );

    struct EditingCtx<'a> {
        test: &'a mut TestCtx<Response>,
        source: &'a Path,
    }

    impl Ctx<Response> for EditingCtx<'_> {
        fn progress(&mut self) {
            self.test.progress();
            // The root scan reports its cache directory first. The next call is a read.
            if self.test.progress_calls == 2 {
                fs::write(self.source, b"changed while hashing").unwrap();
            }
        }
        fn setting(&self, name: &str) -> Option<String> {
            self.test.setting(name)
        }
        fn log(&mut self, level: Level, message: &str) {
            self.test.log(level, message);
        }
        fn data_dir(&self) -> &Path {
            self.test.data_dir()
        }
        fn emit(&mut self, response: Response) {
            self.test.emit(response);
        }
        fn job_id(&self) -> &str {
            self.test.job_id()
        }
        fn stopping(&self) -> bool {
            self.test.stopping()
        }
    }

    test.progress_calls = 0;
    let mut ctx = EditingCtx {
        test: &mut test,
        source: &path,
    };
    assert!(
        matches!(run(request(&path, None), &mut ctx), Err(Error::FileChanged(changed)) if changed == path)
    );
    assert_eq!(
        fs::read_dir(test.data_dir.join("cache")).unwrap().count(),
        0
    );
}
