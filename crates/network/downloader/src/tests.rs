//! Tests against a tiny local HTTP server; never the real internet.

use super::*;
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

fn quick() -> RetryPolicy {
    RetryPolicy {
        max_attempts: 3,
        delay: Duration::ZERO,
        connect_timeout: Duration::from_secs(5),
        read_timeout: Duration::from_secs(5),
    }
}

fn request(url: String, dir: &Path) -> DownloadRequest {
    DownloadRequest {
        url,
        dest_dir: dir.to_path_buf(),
        file_name: None,
        retry: quick(),
    }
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

#[test]
fn downloads_whole_file_under_url_name() {
    let tmp = TempDir::new("whole");
    let (base, _) = serve(vec![ok(b"hello world")]);
    let got = download(&request(format!("{base}/files/report.pdf?x=1"), &tmp.0)).expect("ok");
    assert_eq!(got.path, tmp.0.join("report.pdf"));
    assert_eq!(got.bytes, 11);
    assert_eq!(got.attempts, 1);
    assert!(!got.resumed);
    assert_eq!(fs::read(&got.path).expect("read"), b"hello world");
    assert_eq!(entries(&tmp.0), vec!["report.pdf"]);
}

#[test]
fn uses_given_file_name() {
    let tmp = TempDir::new("named");
    let (base, _) = serve(vec![ok(b"abc")]);
    let mut req = request(format!("{base}/"), &tmp.0);
    req.file_name = Some("mine.txt".into());
    let got = download(&req).expect("ok");
    assert_eq!(got.path, tmp.0.join("mine.txt"));
}

#[test]
fn never_overwrites_an_existing_file() {
    let tmp = TempDir::new("exists");
    fs::write(tmp.0.join("a.txt"), b"old").expect("write");
    let (base, _) = serve(vec![ok(b"new")]);
    let got = download(&request(format!("{base}/a.txt"), &tmp.0)).expect("ok");
    assert_eq!(got.path, tmp.0.join("a (1).txt"));
    assert_eq!(fs::read(tmp.0.join("a.txt")).expect("read"), b"old");
    assert_eq!(fs::read(&got.path).expect("read"), b"new");
}

#[test]
fn not_found_is_not_retried_and_leaves_nothing() {
    let tmp = TempDir::new("404");
    let (base, seen) = serve(vec![status(404), status(404)]);
    let err = download(&request(format!("{base}/x.bin"), &tmp.0)).expect_err("404");
    assert!(matches!(err, DownloadError::Status(404)), "{err}");
    assert_eq!(seen.lock().expect("lock").len(), 1);
    assert!(entries(&tmp.0).is_empty());
}

#[test]
fn server_error_is_retried() {
    let tmp = TempDir::new("500");
    let (base, _) = serve(vec![status(503), ok(b"fine")]);
    let got = download(&request(format!("{base}/f"), &tmp.0)).expect("ok");
    assert_eq!(got.attempts, 2);
    assert_eq!(fs::read(&got.path).expect("read"), b"fine");
}

#[test]
fn gives_up_after_max_attempts() {
    let tmp = TempDir::new("giveup");
    let (base, _) = serve(vec![status(500), status(500), status(500)]);
    let err = download(&request(format!("{base}/f"), &tmp.0)).expect_err("gave up");
    assert!(
        matches!(err, DownloadError::GaveUp { attempts: 3, .. }),
        "{err}"
    );
}

#[test]
fn broken_download_is_resumed_with_range() {
    let tmp = TempDir::new("resume");
    let (base, seen) = serve(vec![cut_short(), partial("4-9/10", b"456789")]);
    let got = download(&request(format!("{base}/data.bin"), &tmp.0)).expect("ok");
    assert!(got.resumed);
    assert_eq!(got.attempts, 2);
    assert_eq!(got.bytes, 10);
    assert_eq!(fs::read(&got.path).expect("read"), b"0123456789");
    let seen = seen.lock().expect("lock");
    assert!(seen[1].to_ascii_lowercase().contains("range: bytes=4-"));
    assert_eq!(entries(&tmp.0), vec!["data.bin"]);
}

#[test]
fn part_file_from_earlier_run_is_resumed() {
    let tmp = TempDir::new("leftover");
    fs::write(tmp.0.join(".data.bin.part"), b"01234").expect("write");
    let (base, _) = serve(vec![partial("5-9/10", b"56789")]);
    let got = download(&request(format!("{base}/data.bin"), &tmp.0)).expect("ok");
    assert!(got.resumed);
    assert_eq!(fs::read(&got.path).expect("read"), b"0123456789");
}

#[test]
fn server_ignoring_range_restarts_from_zero() {
    let tmp = TempDir::new("norange");
    fs::write(tmp.0.join(".data.bin.part"), b"stale").expect("write");
    let (base, _) = serve(vec![ok(b"0123456789")]);
    let got = download(&request(format!("{base}/data.bin"), &tmp.0)).expect("ok");
    assert!(!got.resumed);
    assert_eq!(fs::read(&got.path).expect("read"), b"0123456789");
}

#[test]
fn refused_range_starts_over() {
    let tmp = TempDir::new("416");
    fs::write(tmp.0.join(".data.bin.part"), b"way too long").expect("write");
    let (base, _) = serve(vec![status(416), ok(b"short")]);
    let got = download(&request(format!("{base}/data.bin"), &tmp.0)).expect("ok");
    assert_eq!(fs::read(&got.path).expect("read"), b"short");
}

#[test]
fn half_written_file_never_gets_final_name() {
    let tmp = TempDir::new("half");
    let (base, _) = serve(vec![cut_short()]);
    let mut req = request(format!("{base}/data.bin"), &tmp.0);
    req.retry.max_attempts = 1;
    let err = download(&req).expect_err("broken");
    assert!(matches!(err, DownloadError::GaveUp { .. }), "{err}");
    assert_eq!(entries(&tmp.0), vec![".data.bin.part"]);
}

#[test]
fn rejects_bad_input() {
    let tmp = TempDir::new("bad");
    let err = download(&request("ftp://x/y".into(), &tmp.0)).expect_err("scheme");
    assert!(matches!(err, DownloadError::InvalidUrl(_)));
    let err = download(&request("http://".into(), &tmp.0)).expect_err("empty");
    assert!(matches!(err, DownloadError::InvalidUrl(_)));

    let mut req = request("http://127.0.0.1:1/x".into(), &tmp.0);
    req.file_name = Some("../evil".into());
    assert!(matches!(
        download(&req).expect_err("name"),
        DownloadError::BadFileName(_)
    ));

    let req = request("http://127.0.0.1:1/x".into(), &tmp.0.join("missing"));
    assert!(matches!(
        download(&req).expect_err("dir"),
        DownloadError::DestDirMissing(_)
    ));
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
