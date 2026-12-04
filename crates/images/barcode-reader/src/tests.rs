use super::*;
use au_core::TestCtx;
use tempfile::TempDir;

const QR: &[u8] = include_bytes!("fixtures/qr.png");
const CODE_39: &[u8] = include_bytes!("fixtures/code-39.png");

struct Scratch {
    ctx: TestCtx<Response>,
    input: PathBuf,
    _dir: TempDir,
}

impl Scratch {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self {
            ctx: TestCtx::new(dir.path().join("data")),
            input: dir.path().join("image"),
            _dir: dir,
        }
    }

    fn read(&mut self) -> Result<Response, Error> {
        run(
            Request::Read {
                path: self.input.clone(),
            },
            &mut self.ctx,
        )
    }

    fn write(&self, bytes: &[u8]) {
        fs::write(&self.input, bytes).unwrap();
    }
}

#[test]
fn reads_qr_text_and_reads_a_changed_image_with_the_same_job_id() {
    let mut scratch = Scratch::new();
    scratch.write(QR);
    let response = scratch.read().unwrap();
    assert_eq!(
        response.codes,
        [Code {
            format: "qrcode".into(),
            text: "https://example.invalid/".into(),
        }],
    );
    assert_eq!(scratch.ctx.progress_calls, 2);
    assert!(scratch.ctx.emitted.is_empty());

    scratch.write(CODE_39);
    let response = scratch.read().unwrap();
    assert_eq!(
        response.codes,
        [Code {
            format: "code 39".into(),
            text: "A".into(),
        }],
    );
    assert!(!scratch.ctx.data_dir.join("jobs").exists());
}

#[test]
fn reads_more_than_one_code() {
    let mut scratch = Scratch::new();
    scratch.write(include_bytes!("fixtures/two-qr.png"));
    let response = scratch.read().unwrap();
    let mut texts: Vec<_> = response
        .codes
        .iter()
        .map(|code| code.text.as_str())
        .collect();
    texts.sort_unstable();
    assert_eq!(texts, ["Ava", "https://example.invalid/"]);
    assert_eq!(scratch.ctx.progress_calls, 3);
}

#[test]
fn a_blank_image_has_no_codes() {
    let mut scratch = Scratch::new();
    scratch.write(b"P2\n2 2\n255\n255 255 255 255\n");
    assert_eq!(scratch.read().unwrap(), Response::default());
}

#[test]
fn reports_missing_invalid_and_nonregular_images() {
    let mut scratch = Scratch::new();
    let error = scratch.read().unwrap_err();
    assert!(
        matches!(error, Error::Image { source: ImageError::IoError(error), .. }
        if error.kind() == io::ErrorKind::NotFound)
    );

    scratch.write(b"not an image");
    let error = scratch.read().unwrap_err();
    assert!(matches!(
        error,
        Error::Image {
            source: ImageError::Unsupported(_),
            ..
        }
    ));

    fs::remove_file(&scratch.input).unwrap();
    fs::create_dir(&scratch.input).unwrap();
    let error = scratch.read().unwrap_err();
    assert!(
        matches!(error, Error::Image { source: ImageError::IoError(error), .. }
        if error.kind() == io::ErrorKind::InvalidInput)
    );
}

#[test]
fn removes_old_temps_and_keeps_other_entries() {
    let mut scratch = Scratch::new();
    let data = &scratch.ctx.data_dir;
    let old = data.join(".image.tmp-old");
    let fresh = data.join(".image.tmp-fresh");
    let ordinary = data.join("image.tmp-old");
    let folder = data.join(".image.tmp-folder");
    fs::create_dir(&folder).unwrap();
    fs::write(&fresh, "").unwrap();
    for path in [&old, &ordinary] {
        fs::File::create(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3_601))
            .unwrap();
    }
    scratch.write(QR);
    scratch.read().unwrap();
    assert!(!old.exists());
    assert!(fresh.is_file());
    assert!(ordinary.is_file());
    assert!(folder.is_dir());
    assert_eq!(scratch.ctx.logs.len(), 1);
    assert_eq!(scratch.ctx.logs[0].level, Level::Info);
}

#[test]
fn reports_failed_temp_cleanup() {
    let mut scratch = Scratch::new();
    fs::remove_dir(&scratch.ctx.data_dir).unwrap();
    fs::write(&scratch.ctx.data_dir, "").unwrap();
    assert!(matches!(scratch.read(), Err(Error::Cleanup(_))));
}

#[test]
fn stops_before_reading_the_image() {
    let mut scratch = Scratch::new();
    scratch.ctx.stop_after_emits = Some(0);
    assert_eq!(
        scratch.read().unwrap(),
        Response {
            stopped: true,
            codes: Vec::new(),
        },
    );
    assert_eq!(scratch.ctx.progress_calls, 0);
}

#[test]
fn reports_an_image_with_no_pixels() {
    let mut scratch = Scratch::new();
    scratch.write(b"P2\n0 1\n255\n");
    assert!(matches!(
        scratch.read(),
        Err(Error::Decode(Exceptions::IllegalArgumentException(_)))
    ));
}
