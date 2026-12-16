use super::*;
use au_core::TestCtx;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

const GOOD: &str = "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nabcdef";
const SHORT: &str =
    "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nETag: \"one\"\r\nConnection: close\r\n\r\nabc";
const PARTIAL: &str = "HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\nConnection: close\r\n\r\ndef";
const BUSY: &str =
    "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const MISSING: &str = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

pub(super) struct Scratch(pub TestCtx<Response>);

impl Scratch {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("au-downloader-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(TestCtx::new(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    pub fn get(&mut self, url: &str) -> Result<Response, Error> {
        run(Request::Get { url: url.into() }, &mut self.0)
    }

    fn set(&mut self, setting: &str, value: &str) {
        self.0.settings.insert(setting.into(), value.into());
    }

    fn folder(&self) -> PathBuf {
        self.0.data_dir.join("downloads")
    }

    fn part(&self, url: &str) -> transfer::Part {
        transfer::Part::new(&self.folder(), &parse_url(url).unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
}

struct Reply {
    wire: &'static str,
    stall: Duration,
}

impl From<&'static str> for Reply {
    fn from(wire: &'static str) -> Self {
        Self {
            wire,
            stall: Duration::ZERO,
        }
    }
}

fn serve(
    script: impl IntoIterator<Item = impl Into<Reply>>,
) -> (String, thread::JoinHandle<Vec<String>>) {
    let script: Vec<_> = script.into_iter().map(Into::into).collect();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}/file.txt", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        let mut requests = Vec::new();
        for reply in script {
            let start = Instant::now();
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock
                            && start.elapsed() < Duration::from_secs(5) =>
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("test server accept: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut request = String::new();
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                request.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            requests.push(request.to_ascii_lowercase());
            stream.write_all(reply.wire.as_bytes()).unwrap();
            thread::sleep(reply.stall);
        }
        requests
    });
    (url, server)
}

fn age(path: &Path, seconds: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(seconds))
        .unwrap();
}

fn failed(jobs: &Path) -> Vec<(String, Vec<u8>)> {
    fs::read_dir(jobs)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".pending.failed-")
        })
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().into_owned(),
                fs::read(entry.path()).unwrap(),
            )
        })
        .collect()
}

fn can_read_private(folder: &Path) -> bool {
    let probe = folder.join(".probe");
    fs::write(&probe, "").unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o000)).unwrap();
    let readable = File::open(&probe).is_ok();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o600)).unwrap();
    fs::remove_file(&probe).unwrap();
    readable
}

#[test]
fn downloads_and_replays_the_same_job_without_contacting_the_server() {
    let (url, server) = serve([GOOD]);
    let mut scratch = Scratch::new();
    scratch.0.job_id = "../same".into();
    let reply = scratch.get(&url).unwrap();
    let requests = server.join().unwrap();
    assert!(requests[0].starts_with("get /file.txt http/1.1\r\n"));
    assert!(requests[0].contains("accept-encoding: identity\r\n"));
    assert_eq!(
        reply.path,
        scratch.folder().join("file.txt").canonicalize().unwrap()
    );
    assert_eq!(fs::read(&reply.path).unwrap(), b"abcdef");
    assert!(reply.warnings.is_empty());
    assert!(scratch.0.progress_calls >= 2);
    assert!(scratch.0.emitted.is_empty());
    assert!(!scratch.part(&url).path.exists());
    fs::write(&reply.path, b"edited").unwrap();
    assert_eq!(scratch.get(&url).unwrap(), reply);
    assert_eq!(fs::read(reply.path).unwrap(), b"edited");
}

#[test]
fn retries_and_resumes_with_a_valid_range() {
    let (url, server) = serve([SHORT, PARTIAL]);
    let mut scratch = Scratch::new();
    scratch.set("retry_delay_secs", "0");
    let response = scratch.get(&url).unwrap();
    let requests = server.join().unwrap();
    assert!(!requests[0].contains("\r\nrange:"));
    assert!(requests[1].contains("\r\nrange: bytes=3-\r\n"));
    assert!(requests[1].contains("\r\nif-range: \"one\"\r\n"));
    assert_eq!(fs::read(response.path).unwrap(), b"abcdef");
    assert_eq!(response.warnings.len(), 1);
    assert!(
        scratch
            .0
            .logs
            .iter()
            .any(|line| line.level == Level::Info && line.message.contains("Resumed"))
    );
}

#[test]
fn retains_an_incomplete_file_for_a_later_run() {
    let (url, server) = serve([SHORT, PARTIAL]);
    let mut scratch = Scratch::new();
    scratch.set("max_attempts", "1");
    assert!(matches!(
        scratch.get(&url),
        Err(Error::Download { attempts: 1, .. })
    ));
    let part = scratch.part(&url);
    assert_eq!(fs::read(&part.path).unwrap(), b"abc");
    assert!(!scratch.folder().join("file.txt").exists());
    age(&part.path, 7_200);
    scratch.0.job_id = "later".into();
    let response = scratch.get(&url).unwrap();
    assert!(server.join().unwrap()[1].contains("\r\nrange: bytes=3-\r\n"));
    assert_eq!(fs::read(response.path).unwrap(), b"abcdef");
}

#[test]
fn restarts_if_the_server_returns_the_full_representation() {
    let (url, server) = serve([
        SHORT,
        "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nnew!",
    ]);
    let mut scratch = Scratch::new();
    scratch.set("retry_delay_secs", "0");
    let response = scratch.get(&url).unwrap();
    assert!(server.join().unwrap()[1].contains("\r\nrange: bytes=3-\r\n"));
    assert_eq!(fs::read(response.path).unwrap(), b"new!");
}

#[test]
fn discards_a_mismatched_range_and_retries_from_zero() {
    let wrong = "HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 2-4/6\r\nConnection: close\r\n\r\ncde";
    let (url, server) = serve([SHORT, wrong, GOOD]);
    let mut scratch = Scratch::new();
    scratch.set("retry_delay_secs", "0");
    let response = scratch.get(&url).unwrap();
    let requests = server.join().unwrap();
    assert!(requests[1].contains("\r\nrange: bytes=3-\r\n"));
    assert!(!requests[2].contains("\r\nrange:"));
    assert_eq!(fs::read(response.path).unwrap(), b"abcdef");
    assert_eq!(response.warnings.len(), 2);
}

#[test]
fn expires_old_parts_temps_and_completed_jobs() {
    let (url, server) = serve([SHORT, GOOD, GOOD]);
    let mut scratch = Scratch::new();
    scratch.set("max_attempts", "1");
    scratch.set("part_expiry_hours", "2");
    scratch.set("job_memory_days", "1");
    assert!(matches!(scratch.get(&url), Err(Error::Download { .. })));
    let part = scratch.part(&url).path;
    age(&part, 7_300);
    let old = scratch.folder().join(".file.tmp-old");
    let young = scratch.folder().join(".file.tmp-young");
    let old_job_temp = scratch.0.data_dir.join("jobs/.job.tmp-old");
    let old_data_temp = scratch.0.data_dir.join(".data.tmp-old");
    for path in [&old, &young, &old_job_temp, &old_data_temp] {
        fs::write(path, "").unwrap();
    }
    for path in [&old, &old_job_temp, &old_data_temp] {
        age(path, 3_700);
    }
    let first = scratch.get(&url).unwrap();
    assert!(!part.exists());
    assert!(young.is_file());
    for path in [&old, &old_job_temp, &old_data_temp] {
        assert!(!path.exists());
        assert!(
            scratch
                .0
                .logs
                .iter()
                .any(|line| line.level == Level::Info
                    && line.message.contains(path.to_str().unwrap()))
        );
    }
    let record = scratch
        .0
        .data_dir
        .join("jobs")
        .join(files::job_key(&scratch.0.job_id));
    age(&record, 87_000);
    let second = scratch.get(&url).unwrap();
    assert_ne!(first.path, second.path);
    assert!(first.path.exists());
    assert!(!server.join().unwrap()[1].contains("\r\nrange:"));
}

#[test]
fn accepts_absolute_folder_and_preserves_an_existing_file() {
    let (url, server) = serve([GOOD]);
    let mut scratch = Scratch::new();
    let folder = scratch.0.data_dir.join("external");
    scratch.set("folder", folder.to_str().unwrap());
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("file.txt"), "original").unwrap();
    let response = scratch.get(&url).unwrap();
    server.join().unwrap();
    assert_eq!(
        response.path,
        folder.canonicalize().unwrap().join("file-1.txt")
    );
    assert_eq!(
        fs::read_to_string(folder.join("file.txt")).unwrap(),
        "original"
    );
}

#[test]
fn accepts_relative_folder_and_enforces_retry_count() {
    let (url, server) = serve([BUSY, BUSY]);
    let mut scratch = Scratch::new();
    scratch.set("folder", "nested/custom");
    scratch.set("max_attempts", "2");
    scratch.set("retry_delay_secs", "0");
    assert!(
        matches!(scratch.get(&url), Err(Error::Download { attempts: 2, reason }) if reason == "HTTP 503")
    );
    assert_eq!(server.join().unwrap().len(), 2);
    assert!(scratch.0.data_dir.join("nested/custom").is_dir());
}

#[test]
fn permanent_http_failure_never_publishes_a_file() {
    let (url, server) = serve([MISSING]);
    let mut scratch = Scratch::new();
    assert!(
        matches!(scratch.get(&url), Err(Error::Download { attempts: 1, reason }) if reason == "HTTP 404")
    );
    server.join().unwrap();
    assert!(
        scratch
            .folder()
            .join("file.txt")
            .symlink_metadata()
            .is_err()
    );
}

#[test]
fn times_out_a_stalled_body_and_retries() {
    let (url, server) = serve([
        Reply {
            wire: SHORT,
            stall: Duration::from_millis(1_400),
        },
        GOOD.into(),
    ]);
    let mut scratch = Scratch::new();
    scratch.set("connect_timeout_secs", "2");
    scratch.set("read_timeout_secs", "1");
    scratch.set("retry_delay_secs", "0");
    let response = scratch.get(&url).unwrap();
    assert!(
        response.warnings[0]
            .to_ascii_lowercase()
            .contains("timeout")
    );
    assert_eq!(fs::read(response.path).unwrap(), b"abcdef");
    server.join().unwrap();
}

#[test]
fn rejects_invalid_settings() {
    let mut scratch = Scratch::new();
    for (name, value) in [
        ("folder", ""),
        ("max_attempts", "0"),
        ("retry_delay_secs", "-1"),
        ("connect_timeout_secs", "0"),
        ("read_timeout_secs", "0"),
        ("connect_timeout_secs", "18446744073709551615"),
        ("part_expiry_hours", "18446744073709551615"),
        ("job_memory_days", "bad"),
    ] {
        scratch.set(name, value);
        assert!(
            matches!(scratch.get("invalid"), Err(Error::InvalidSetting { name: actual, .. }) if actual == name)
        );
        scratch.0.settings.remove(name);
    }
}

#[test]
fn rejects_invalid_urls() {
    let mut scratch = Scratch::new();
    for url in [
        "",
        "file:///private",
        "/relative",
        "https://",
        "http://a@b/",
    ] {
        assert!(matches!(scratch.get(url), Err(Error::InvalidUrl)), "{url}");
    }
}

#[test]
fn returns_early_when_stopping() {
    let mut scratch = Scratch::new();
    scratch.0.stop_after_emits = Some(0);
    assert!(matches!(
        scratch.get("http://127.0.0.1/file"),
        Err(Error::Stopped)
    ));
    assert!(!scratch.folder().exists());
}

#[test]
fn reports_file_errors_and_corrupt_job_replies() {
    let mut scratch = Scratch::new();
    fs::write(scratch.folder(), "not a folder").unwrap();
    assert!(matches!(scratch.get("invalid"), Err(Error::Io(_))));
    fs::remove_file(scratch.folder()).unwrap();
    let jobs = scratch.0.data_dir.join("jobs");
    fs::write(
        jobs.join(files::job_key(&scratch.0.job_id)),
        b"invalid record",
    )
    .unwrap();
    assert!(matches!(scratch.get("invalid"), Err(Error::Record(_))));
}

#[test]
fn warns_about_unreadable_cleanup_entries_and_returns_the_path() {
    let (url, server) = serve([GOOD]);
    let mut scratch = Scratch::new();
    fs::create_dir_all(scratch.folder().join(".file.tmp-directory")).unwrap();
    let response = scratch.get(&url).unwrap();
    server.join().unwrap();
    assert!(response.path.is_file());
    assert_eq!(response.warnings.len(), 1);
    assert!(
        scratch
            .0
            .logs
            .iter()
            .any(|line| line.level == Level::Yellow)
    );
}

#[test]
fn concurrent_calls_for_one_job_download_once() {
    let (url, server) = serve([GOOD]);
    let mut scratch = Scratch::new();
    let mut other = TestCtx::new(&scratch.0.data_dir);
    let (first, second) = thread::scope(|scope| {
        let first = scope.spawn(|| scratch.get(&url));
        let second = run(Request::Get { url: url.clone() }, &mut other);
        (first.join().unwrap().unwrap(), second.unwrap())
    });
    assert_eq!(first, second);
    assert_eq!(server.join().unwrap().len(), 1);
    assert_eq!(fs::read_dir(scratch.folder()).unwrap().count(), 1);
}

#[test]
fn restarts_when_the_partial_file_has_no_strong_validator() {
    let short =
        "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nETag: W/\"old\"\r\nConnection: close\r\n\r\nold";
    let (url, server) = serve([short, GOOD]);
    let mut scratch = Scratch::new();
    scratch.set("retry_delay_secs", "0");
    let response = scratch.get(&url).unwrap();
    assert!(!server.join().unwrap()[1].contains("\r\nrange:"));
    assert_eq!(fs::read(response.path).unwrap(), b"abcdef");
}

#[test]
fn retries_with_increasing_delay_by_default() {
    let (url, server) = serve([BUSY, BUSY, GOOD]);
    let mut scratch = Scratch::new();
    let start = Instant::now();
    let response = scratch.get(&url).unwrap();
    assert!(start.elapsed() >= Duration::from_secs(3));
    assert_eq!(response.warnings.len(), 2);
    assert_eq!(server.join().unwrap().len(), 3);
}

#[test]
fn quarantines_a_damaged_journal_and_downloads() {
    let (url, server) = serve([GOOD]);
    let mut scratch = Scratch::new();
    let jobs = scratch.0.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let jobs = jobs.canonicalize().unwrap();
    let first = b"not a pending record";
    fs::write(jobs.join(".pending"), first).unwrap();
    let reply = scratch.get(&url).unwrap();
    server.join().unwrap();
    assert!(reply.path.is_file());
    assert!(!jobs.join(".pending").exists());
    let quarantined = failed(&jobs);
    assert_eq!(quarantined.len(), 1);
    assert_eq!(quarantined[0].1, first.to_vec());
    assert!(scratch.0.logs.iter().any(|line| line.level == Level::Red));

    let (url, server) = serve([GOOD]);
    scratch.0.job_id = "second".into();
    fs::write(jobs.join(".pending"), b"another bad record").unwrap();
    scratch.get(&url).unwrap();
    server.join().unwrap();
    let quarantined = failed(&jobs);
    assert_eq!(quarantined.len(), 2);
    assert_ne!(quarantined[0].0, quarantined[1].0);
}

#[test]
fn keeps_the_journal_on_a_transient_error() {
    let mut scratch = Scratch::new();
    let jobs = scratch.0.data_dir.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    if can_read_private(&jobs) {
        return;
    }
    let pending = jobs.join(".pending");
    fs::write(&pending, "kept").unwrap();
    fs::set_permissions(&pending, fs::Permissions::from_mode(0o000)).unwrap();
    let result = scratch.get("http://127.0.0.1/file");
    fs::set_permissions(&pending, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(result, Err(Error::Io(_))));
    assert_eq!(fs::read(&pending).unwrap(), b"kept");
    assert!(failed(&jobs).is_empty());
}
