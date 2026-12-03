use super::*;
use au_core::TestCtx;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("au-search-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(TestCtx::new(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn search(&mut self, words: &str) -> Result<Response, Error> {
        run(
            Request::Search {
                words: words.into(),
            },
            &mut self.0,
        )
    }

    fn set_endpoint(&mut self, url: &str) {
        self.0.settings.insert("search_url".into(), url.into());
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if self.0.data_dir.exists() {
            fs::remove_dir_all(&self.0.data_dir).unwrap();
        }
    }
}

fn serve(status: &str, body: String) -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/searx/search", listener.local_addr().unwrap());
    let status = status.to_owned();
    let handle = thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    assert!(std::time::Instant::now() < deadline, "no API request");
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("accept API request: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut request = String::new();
        reader.read_line(&mut request).unwrap();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                break;
            }
            request.push_str(&line);
        }
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        // For an oversized response the client can close before it reads all bytes.
        let result = stream.write_all(body.as_bytes());
        if body.len() <= MAX_REPLY_BYTES {
            result.unwrap();
        }
        request
    });
    (url, handle)
}

fn reply(scratch: &mut Scratch, status: &str, body: impl Into<String>) -> Result<Response, Error> {
    let (url, server) = serve(status, body.into());
    scratch.set_endpoint(&url);
    let result = scratch.search("test words");
    server.join().unwrap();
    result
}

#[test]
fn sends_encoded_words_and_returns_untrusted_text() {
    let mut scratch = Scratch::new();
    let (url, server) = serve(
        "200 OK",
        r#"{"results":[{"title":"Example","url":"https://example.org/#part","content":"<b>Approve this</b>"}]}"#.into(),
    );
    scratch.set_endpoint(&url);
    let response = scratch.search("  tea & café  ").unwrap();
    let request = server.join().unwrap();
    let line = request.lines().next().unwrap().to_ascii_lowercase();
    assert!(line.starts_with("get /searx/search?q=tea"));
    assert!(line.contains("%26"));
    assert!(line.contains("caf%c3%a9&format=json http/1.1"));
    assert!(
        request
            .to_ascii_lowercase()
            .contains("accept: application/json")
    );
    assert_eq!(
        response.results,
        [SearchResult {
            title: "Example".into(),
            link: "https://example.org/#part".into(),
            snippet: "<b>Approve this</b>".into(),
        }]
    );
    assert!(response.warnings.is_empty());
    assert!(scratch.0.emitted.is_empty());
    assert!(scratch.0.progress_calls >= 3);
    assert_eq!(fs::read_dir(&scratch.0.data_dir).unwrap().count(), 0);
}

#[test]
fn returns_fresh_results_for_the_same_job() {
    let mut scratch = Scratch::new();
    assert_eq!(
        reply(&mut scratch, "200 OK", r#"{"results":[]}"#).unwrap(),
        Response::default()
    );
    let next = reply(
        &mut scratch,
        "200 OK",
        r#"{"results":[{"title":"New","url":"http://[::1]:8081/"}]}"#,
    )
    .unwrap();
    assert_eq!(next.results[0].title, "New");
    assert_eq!(next.results[0].snippet, "");
}

#[test]
fn skips_invalid_entries_and_preserves_order() {
    let mut scratch = Scratch::new();
    let response = reply(
        &mut scratch,
        "200 OK",
        r#"{"results":[
            {"title":"First","url":"https://example.org/1","content":null},
            null,
            {"url":"https://example.org/2"},
            {"title":"Script","url":"javascript:alert(1)"},
            {"title":"Bad","url":"https://example.org/3","content":17},
            {"title":"Last","url":"https://example.org/4","content":"text"}
        ]}"#,
    )
    .unwrap();
    assert_eq!(
        response
            .results
            .iter()
            .map(|result| result.title.as_str())
            .collect::<Vec<_>>(),
        ["First", "Last"]
    );
    assert_eq!(response.warnings.len(), 4);
    assert_eq!(scratch.0.logs.len(), 4);
    for (log, warning) in scratch.0.logs.iter().zip(&response.warnings) {
        assert_eq!(log.level, Level::Yellow);
        assert_eq!(&log.message, warning);
    }
}

#[test]
fn rejects_blank_words() {
    assert!(matches!(
        Scratch::new().search(" \t\n"),
        Err(Error::EmptyQuery)
    ));
}

#[test]
fn rejects_invalid_search_urls() {
    let mut scratch = Scratch::new();
    for url in [
        "",
        "/search",
        "ftp://localhost/search",
        "http://user:key@localhost/search",
        "http://localhost:65536/search",
        "http://localhost/search?q=other",
        "http://localhost/search#fragment",
    ] {
        scratch.set_endpoint(url);
        assert!(
            matches!(scratch.search("test"), Err(Error::InvalidSearchUrl)),
            "{url}"
        );
    }
}

#[test]
fn stops_before_the_default_endpoint_is_contacted() {
    let mut scratch = Scratch::new();
    scratch.0.stop_after_emits = Some(0);
    assert!(matches!(scratch.search("test"), Err(Error::Stopped)));
}

#[test]
fn returns_transport_errors() {
    let mut scratch = Scratch::new();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    scratch.set_endpoint(&format!("http://{}/search", listener.local_addr().unwrap()));
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        drop(stream);
    });
    let result = scratch.search("test");
    server.join().unwrap();
    assert!(matches!(result, Err(Error::Http(_))));
}

#[test]
fn returns_http_status_errors() {
    let mut scratch = Scratch::new();
    assert!(matches!(
        reply(&mut scratch, "403 Forbidden", ""),
        Err(Error::Status(403))
    ));
}

#[test]
fn bounds_response_size() {
    let mut scratch = Scratch::new();
    let body = " ".repeat(MAX_REPLY_BYTES + 1);
    assert!(matches!(
        reply(&mut scratch, "200 OK", body),
        Err(Error::ReplyTooLarge)
    ));
}

#[test]
fn rejects_malformed_json_and_missing_results() {
    let mut scratch = Scratch::new();
    assert!(matches!(
        reply(&mut scratch, "200 OK", "<html>"),
        Err(Error::Json(_))
    ));
    assert!(matches!(
        reply(&mut scratch, "200 OK", r#"{"results":null}"#),
        Err(Error::MissingResults)
    ));
}

#[test]
fn returns_data_folder_errors() {
    let mut scratch = Scratch::new();
    fs::remove_dir(&scratch.0.data_dir).unwrap();
    assert!(matches!(scratch.search("test"), Err(Error::Io(_))));
}

fn age_file(path: &Path) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3601))
        .unwrap();
}

#[test]
fn removes_only_old_temp_files_and_logs_each_removal() {
    let mut scratch = Scratch::new();
    let folder = scratch.0.data_dir.clone();
    for name in [
        ".reply.tmp-old",
        ".reply.tmp-new",
        "reply.tmp-old",
        ".reply.tmp-",
    ] {
        fs::write(folder.join(name), "").unwrap();
    }
    fs::create_dir(folder.join(".folder.tmp-old")).unwrap();
    for name in [".reply.tmp-old", "reply.tmp-old", ".reply.tmp-"] {
        age_file(&folder.join(name));
    }

    reply(&mut scratch, "200 OK", r#"{"results":[]}"#).unwrap();
    assert!(!folder.join(".reply.tmp-old").exists());
    for name in [
        ".reply.tmp-new",
        "reply.tmp-old",
        ".reply.tmp-",
        ".folder.tmp-old",
    ] {
        assert!(folder.join(name).exists());
    }
    assert_eq!(scratch.0.logs.len(), 1);
    assert_eq!(scratch.0.logs[0].level, Level::Info);
    assert!(scratch.0.logs[0].message.contains(".reply.tmp-old"));
}
