use super::*;
use au_core::TestCtx;
use std::fs::File;
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

static SCRIPT_ACCESS: Mutex<()> = Mutex::new(());
const HEADER: &str =
    "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext";

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("au-ocr-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => {
                    let tool = path.join("fake-tesseract");
                    return Self(
                        TestCtx::new(path).with_setting("tesseract_path", tool.to_str().unwrap()),
                    );
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn tool(&self, script: &str) {
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        let tool = self.0.data_dir.join("fake-tesseract");
        fs::write(&tool, format!("#!/bin/sh\nset -eu\n{script}\n")).unwrap();
        fs::set_permissions(tool, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn read(&mut self, image: Image) -> Result<Response, Error> {
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        run(Request::Read { image }, &mut self.0)
    }

    fn read_bytes(&mut self) -> Result<Response, Error> {
        self.read(Image::Bytes(b"sample".to_vec()))
    }

    fn blank_tool(&self) {
        self.tool(&format!("cat > /dev/null\nprintf '%s\\n' '{HEADER}'"));
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
}

#[test]
fn reads_file_fresh_for_the_same_job_and_keeps_it_unchanged() {
    let mut scratch = Scratch::new();
    scratch.tool(&format!(
        r#"
        [ "$*" = 'stdin stdout -l eng tsv' ]
        word=$(cat)
        printf '%s\n' '{HEADER}'
        printf '4\t1\t1\t1\t1\t0\t2\t3\t40\t10\t-1\t\n'
        printf '5\t1\t1\t1\t1\t1\t2\t3\t20\t10\t90\t%s\n' "$word"
        printf '5\t1\t1\t1\t1\t2\t24\t3\t18\t10\t90\tworld\n'
        printf '4\t2\t1\t1\t1\t0\t4\t5\t12\t7\t-1\t\n'
        printf '5\t2\t1\t1\t1\t1\t4\t5\t12\t7\t90\t世界\n'
        "#
    ));
    let path = scratch.0.data_dir.join("image");
    for word in ["Hello", "Goodbye"] {
        fs::write(&path, word).unwrap();
        let result = scratch.read(Image::File(path.clone())).unwrap();
        assert_eq!(result.text, format!("{word} world\n世界"));
        assert_eq!(
            result.lines,
            [
                Line {
                    text: format!("{word} world"),
                    page: 0,
                    left: 2,
                    top: 3,
                    width: 40,
                    height: 10
                },
                Line {
                    text: "世界".into(),
                    page: 1,
                    left: 4,
                    top: 5,
                    width: 12,
                    height: 7
                },
            ]
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), word);
    }
    assert_eq!(scratch.0.progress_calls, 6);
    assert!(scratch.0.emitted.is_empty());
    assert!(!scratch.0.data_dir.join("jobs").exists());
}

#[test]
fn reads_large_image_bytes_with_configured_language_and_handles_blank_output() {
    let mut scratch = Scratch::new();
    scratch
        .0
        .settings
        .insert("language".into(), "eng+fra".into());
    scratch.tool(&format!(
        r#"
        [ "$*" = 'stdin stdout -l eng+fra tsv' ]
        [ "$(wc -c)" -eq 262144 ]
        printf '%s\n' '{HEADER}'
        "#
    ));
    let result = scratch.read(Image::Bytes(vec![0; 262_144])).unwrap();
    assert_eq!(
        result,
        Response {
            text: String::new(),
            lines: vec![]
        }
    );
}

#[test]
fn rejects_invalid_settings() {
    let mut scratch = Scratch::new();
    for (name, value) in [
        ("language", ""),
        ("language", "eng+"),
        ("language", "--bad"),
        ("tesseract_path", " "),
        ("tesseract_path", "x\0y"),
    ] {
        let saved = scratch.0.settings.insert(name.into(), value.into());
        assert!(
            matches!(scratch.read_bytes(), Err(Error::InvalidSetting { name: bad, .. }) if bad == name)
        );
        scratch.0.settings.remove(name);
        if let Some(saved) = saved {
            scratch.0.settings.insert(name.into(), saved);
        }
    }
}

#[test]
fn returns_file_and_launch_errors() {
    let mut scratch = Scratch::new();
    let folder = scratch.0.data_dir.clone();
    assert!(
        matches!(scratch.read(Image::File(folder.clone())), Err(Error::Io(e)) if e.kind() == io::ErrorKind::InvalidInput)
    );
    assert!(
        matches!(scratch.read(Image::File(folder.join("missing"))), Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound)
    );
    assert!(
        matches!(scratch.read_bytes(), Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound && e.to_string().contains("fake-tesseract"))
    );
}

#[test]
fn reports_tool_status_and_diagnostics() {
    let mut scratch = Scratch::new();
    scratch.tool("printf 'bad image\\n' >&2\nexit 23");
    assert!(matches!(
        scratch.read_bytes(),
        Err(Error::ToolFailed { status, stderr }) if status.code() == Some(23) && stderr == "bad image"
    ));
}

#[test]
fn rejects_malformed_output() {
    let mut scratch = Scratch::new();
    for (output, row) in [
        ("wrong header".to_owned(), 1),
        (format!("{HEADER}\nbroken"), 2),
        (format!("{HEADER}\n4\t0\t1\t1\t1\t0\t2\t3\t40\t10\t-1\t"), 2),
        (
            format!("{HEADER}\n5\t1\t1\t1\t1\t1\t2\t3\t40\t10\t95\torphan"),
            2,
        ),
    ] {
        scratch.tool(&format!("cat > /dev/null\nprintf '%s\\n' '{output}'"));
        assert!(
            matches!(scratch.read_bytes(), Err(Error::InvalidOutput { row: bad }) if bad == row)
        );
    }
}

#[test]
fn stops_before_launch() {
    let mut scratch = Scratch::new();
    scratch.0.stop_after_emits = Some(0);
    assert!(matches!(scratch.read_bytes(), Err(Error::Stopped)));
}

#[test]
fn removes_only_old_temp_files() {
    let mut scratch = Scratch::new();
    scratch.blank_tool();
    for (name, old) in [
        (".image.tmp-stale", true),
        (".image.tmp-new", false),
        ("image.tmp-user", true),
    ] {
        let path = scratch.0.data_dir.join(name);
        let file = File::create(path).unwrap();
        if old {
            file.set_modified(SystemTime::now() - Duration::from_secs(3601))
                .unwrap();
        }
    }
    scratch.read_bytes().unwrap();
    assert!(!scratch.0.data_dir.join(".image.tmp-stale").exists());
    assert!(scratch.0.data_dir.join(".image.tmp-new").exists());
    assert!(scratch.0.data_dir.join("image.tmp-user").exists());
    assert_eq!(scratch.0.logs.len(), 1);
    assert_eq!(scratch.0.logs[0].level, Level::Info);
    assert!(scratch.0.logs[0].message.contains(".image.tmp-stale"));
}
