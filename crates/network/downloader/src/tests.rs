//! Tests against a tiny local HTTP server; never the real internet.

use super::*;
use au_core::TestCtx;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

/// One scripted reply: raw bytes to send, then the connection is closed.
type Reply = Vec<u8>;

/// Starts a server that answers each connection with the next scripted reply and
/// records each request's head. Returns the base URL and the recorded requests.
fn serve(replies: Vec<Reply>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = Arc::clone(&seen);
    thread::spawn(move || {
        for reply in replies {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut head = String::new();
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            seen2.lock().expect("lock").push(head);
            let _ = stream.write_all(&reply);
            let _ = stream.flush();
        }
    });
    (format!("http://{addr}"), seen)
}

fn ok(body: &[u8]) -> Reply {
    let mut r = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    r.extend_from_slice(body);
    r
}

fn status(code: u16) -> Reply {
    format!("HTTP/1.1 {code} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
}

fn partial(range: &str, body: &[u8]) -> Reply {
    let mut r = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {range}\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    r.extend_from_slice(body);
    r
}

/// Promises 10 bytes but sends only "0123" before closing.
fn cut_short() -> Reply {
    let mut r = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n".to_vec();
    r.extend_from_slice(b"0123");
    r
}

/// A test context with no retry delay and three tries, the data folder in `tmp`.
fn ctx(tmp: &TempDir) -> TestCtx<Response> {
    TestCtx::new(tmp.0.clone())
        .with_setting("retry_delay_secs", "0")
        .with_setting("max_attempts", "3")
        .with_setting("connect_timeout_secs", "5")
        .with_setting("read_timeout_secs", "5")
}

fn get(url: String, ctx: &mut TestCtx<Response>) -> Result<Response, Error> {
    run(Request::Get { url }, ctx)
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!("downloader-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("mkdir");
        Self(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn entries(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .expect("read_dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn downloads(tmp: &TempDir) -> PathBuf {
    tmp.0.join("downloads")
}

#[test]
fn downloads_whole_file_under_url_name() {
    let tmp = TempDir::new("whole");
    let (base, _) = serve(vec![ok(b"hello world")]);
    let mut c = ctx(&tmp);
    let got = get(format!("{base}/files/report.pdf?x=1"), &mut c).expect("ok");
    assert_eq!(got.path, downloads(&tmp).join("report.pdf"));
    assert!(got.path.is_absolute());
    assert_eq!(fs::read(&got.path).expect("read"), b"hello world");
    assert_eq!(entries(&downloads(&tmp)), vec!["report.pdf"]);
    assert_eq!(c.progress_calls, 1);
}

#[test]
fn progress_once_per_chunk() {
    let tmp = TempDir::new("progress");
    let body = vec![7u8; 200 * 1024];
    let (base, _) = serve(vec![ok(&body)]);
    let mut c = ctx(&tmp);
    let got = get(format!("{base}/big.bin"), &mut c).expect("ok");
    assert_eq!(fs::read(&got.path).expect("read"), body);
    // Each read is at most 64 KiB, so 200 KiB takes at least 4 chunks.
    assert!(c.progress_calls >= 4, "{}", c.progress_calls);
}

#[test]
fn folder_setting_is_used() {
    let tmp = TempDir::new("folder");
    let target = tmp.0.join("elsewhere");
    let (base, _) = serve(vec![ok(b"abc")]);
    let mut c = ctx(&tmp).with_setting("folder", target.to_str().expect("utf8"));
    let got = get(format!("{base}/a.txt"), &mut c).expect("ok");
    assert_eq!(got.path, target.join("a.txt"));
}

#[test]
fn never_overwrites_an_existing_file() {
    let tmp = TempDir::new("exists");
    fs::create_dir_all(downloads(&tmp)).expect("mkdir");
    fs::write(downloads(&tmp).join("a.txt"), b"old").expect("write");
    let (base, _) = serve(vec![ok(b"new")]);
    let got = get(format!("{base}/a.txt"), &mut ctx(&tmp)).expect("ok");
    assert_eq!(got.path, downloads(&tmp).join("a (1).txt"));
    assert_eq!(
        fs::read(downloads(&tmp).join("a.txt")).expect("read"),
        b"old"
    );
    assert_eq!(fs::read(&got.path).expect("read"), b"new");
}

#[test]
fn not_found_is_not_retried_and_leaves_nothing() {
    let tmp = TempDir::new("404");
    let (base, seen) = serve(vec![status(404), status(404)]);
    let err = get(format!("{base}/x.bin"), &mut ctx(&tmp)).expect_err("404");
    assert!(matches!(err, Error::Status(404)), "{err}");
    assert_eq!(seen.lock().expect("lock").len(), 1);
    assert!(entries(&downloads(&tmp)).is_empty());
}

#[test]
fn connection_refused_gives_up() {
    let tmp = TempDir::new("refused");
    let port = TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port();
    let err = get(format!("http://127.0.0.1:{port}/f"), &mut ctx(&tmp)).expect_err("refused");
    assert!(matches!(err, Error::GaveUp { attempts: 3, .. }), "{err}");
    assert!(entries(&downloads(&tmp)).is_empty());
}

#[test]
fn server_error_is_retried() {
    let tmp = TempDir::new("500");
    let (base, seen) = serve(vec![status(503), ok(b"fine")]);
    let got = get(format!("{base}/f"), &mut ctx(&tmp)).expect("ok");
    assert_eq!(seen.lock().expect("lock").len(), 2);
    assert_eq!(fs::read(&got.path).expect("read"), b"fine");
}

#[test]
fn gives_up_after_max_attempts() {
    let tmp = TempDir::new("giveup");
    let (base, _) = serve(vec![status(500), status(500), status(500)]);
    let err = get(format!("{base}/f"), &mut ctx(&tmp)).expect_err("gave up");
    assert!(matches!(err, Error::GaveUp { attempts: 3, .. }), "{err}");
}

#[test]
fn broken_download_is_resumed_with_range() {
    let tmp = TempDir::new("resume");
    let (base, seen) = serve(vec![cut_short(), partial("4-9/10", b"456789")]);
    let got = get(format!("{base}/data.bin"), &mut ctx(&tmp)).expect("ok");
    assert_eq!(fs::read(&got.path).expect("read"), b"0123456789");
    let seen = seen.lock().expect("lock");
    assert!(seen[1].to_ascii_lowercase().contains("range: bytes=4-"));
    assert_eq!(entries(&downloads(&tmp)), vec!["data.bin"]);
}

#[test]
fn part_file_from_earlier_run_is_resumed() {
    let tmp = TempDir::new("leftover");
    fs::create_dir_all(downloads(&tmp)).expect("mkdir");
    fs::write(downloads(&tmp).join(".data.bin.part"), b"01234").expect("write");
    let (base, _) = serve(vec![partial("5-9/10", b"56789")]);
    let got = get(format!("{base}/data.bin"), &mut ctx(&tmp)).expect("ok");
    assert_eq!(fs::read(&got.path).expect("read"), b"0123456789");
}

fn age(path: &Path, hours: u64) {
    let when = SystemTime::now() - Duration::from_secs(hours * 3600);
    File::options()
        .write(true)
        .open(path)
        .expect("open")
        .set_modified(when)
        .expect("set_modified");
}

#[test]
fn expired_part_files_are_deleted_fresh_ones_kept() {
    let tmp = TempDir::new("expiry");
    let dir = downloads(&tmp);
    fs::create_dir_all(&dir).expect("mkdir");
    for name in [".old.bin.part", ".new.bin.part", "old.bin"] {
        fs::write(dir.join(name), b"x").expect("write");
    }
    age(&dir.join(".old.bin.part"), 25);
    age(&dir.join("old.bin"), 25);
    age(&dir.join(".new.bin.part"), 23);
    let (base, _) = serve(vec![ok(b"y")]);
    let mut c = ctx(&tmp);
    get(format!("{base}/other.bin"), &mut c).expect("ok");
    assert_eq!(entries(&dir), vec![".new.bin.part", "old.bin", "other.bin"]);
    assert!(
        c.logs
            .iter()
            .any(|l| l.message.contains("expired part file"))
    );
}

#[test]
fn expiry_setting_is_used() {
    let tmp = TempDir::new("expiry-setting");
    let dir = downloads(&tmp);
    fs::create_dir_all(&dir).expect("mkdir");
    fs::write(dir.join(".a.part"), b"x").expect("write");
    age(&dir.join(".a.part"), 3);
    let (base, _) = serve(vec![ok(b"y")]);
    let mut c = ctx(&tmp).with_setting("part_expiry_hours", "2");
    get(format!("{base}/b.bin"), &mut c).expect("ok");
    assert_eq!(entries(&dir), vec!["b.bin"]);
}

#[test]
fn server_ignoring_range_restarts_from_zero() {
    let tmp = TempDir::new("norange");
    fs::create_dir_all(downloads(&tmp)).expect("mkdir");
    fs::write(downloads(&tmp).join(".data.bin.part"), b"stale").expect("write");
    let (base, _) = serve(vec![ok(b"0123456789")]);
    let got = get(format!("{base}/data.bin"), &mut ctx(&tmp)).expect("ok");
    assert_eq!(fs::read(&got.path).expect("read"), b"0123456789");
}

#[test]
fn refused_range_starts_over() {
    let tmp = TempDir::new("416");
    fs::create_dir_all(downloads(&tmp)).expect("mkdir");
    fs::write(downloads(&tmp).join(".data.bin.part"), b"way too long").expect("write");
    let (base, _) = serve(vec![status(416), ok(b"short")]);
    let got = get(format!("{base}/data.bin"), &mut ctx(&tmp)).expect("ok");
    assert_eq!(fs::read(&got.path).expect("read"), b"short");
}

#[test]
fn interrupted_download_never_gets_final_name() {
    let tmp = TempDir::new("half");
    let (base, _) = serve(vec![cut_short()]);
    let mut c = ctx(&tmp).with_setting("max_attempts", "1");
    let err = get(format!("{base}/data.bin"), &mut c).expect_err("broken");
    assert!(matches!(err, Error::GaveUp { attempts: 1, .. }), "{err}");
    assert_eq!(entries(&downloads(&tmp)), vec![".data.bin.part"]);
    assert_eq!(
        fs::read(downloads(&tmp).join(".data.bin.part")).expect("read"),
        b"0123"
    );
}

#[test]
fn stops_when_asked() {
    let tmp = TempDir::new("stop");
    let mut c = ctx(&tmp);
    c.stop_after_emits = Some(0);
    let err = get("http://127.0.0.1:1/f".into(), &mut c).expect_err("stopped");
    assert!(matches!(err, Error::Stopped), "{err}");
}

#[test]
fn rejects_bad_input() {
    let tmp = TempDir::new("bad");
    let err = get("ftp://x/y".into(), &mut ctx(&tmp)).expect_err("scheme");
    assert!(matches!(err, Error::InvalidUrl(_)));
    let err = get("http://".into(), &mut ctx(&tmp)).expect_err("empty");
    assert!(matches!(err, Error::InvalidUrl(_)));

    let mut c = ctx(&tmp).with_setting("max_attempts", "many");
    let err = get("http://127.0.0.1:1/x".into(), &mut c).expect_err("setting");
    assert!(matches!(err, Error::BadSetting { .. }), "{err}");
}

#[test]
fn file_names_from_urls() {
    assert_eq!(file_name_from_url("https://h/a/b/c.zip"), "c.zip");
    assert_eq!(
        file_name_from_url("https://h/a/my%20file.txt?q#f"),
        "my file.txt"
    );
    assert_eq!(file_name_from_url("https://h/"), FALLBACK_FILE_NAME);
    assert_eq!(file_name_from_url("https://h"), FALLBACK_FILE_NAME);
    assert_eq!(file_name_from_url("https://h/a/%2e%2e"), FALLBACK_FILE_NAME);
    assert_eq!(file_name_from_url("https://h/a%2Fb"), FALLBACK_FILE_NAME);
}

#[test]
fn parses_content_range() {
    assert_eq!(content_range_start("bytes 4-9/10"), Some(4));
    assert_eq!(content_range_start("bytes 0-0/*"), Some(0));
    assert_eq!(content_range_start("bytes */10"), None);
}
