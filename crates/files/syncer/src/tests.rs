use super::*;
use au_core::TestCtx;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::thread;

const KEY: &str = "test-key-0123456789";
const LEGACY_B: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBA";

fn dev(c: char) -> String {
    match c {
        'A' => "AAAAAAA-AAAAAAA-AAAAAAA-AAAAAAA-AAAAAAA-AAAAAAA-AAAAAAA-AAAAAQQ",
        'B' => "BBBBBBB-BBBBBBN-BBBBBBB-BBBBBBN-BBBBBBB-BBBBBBN-BBBBBBB-BBBBBAO",
        'C' => "CCCCCCC-CCCCCC2-CCCCCCC-CCCCCC2-CCCCCCC-CCCCCC2-CCCCCCC-CCCCCA4",
        'D' => "DDDDDDD-DDDDDDH-DDDDDDD-DDDDDDH-DDDDDDD-DDDDDDH-DDDDDDD-DDDDDAK",
        _ => panic!("no device fixture for {c}"),
    }
    .into()
}

struct Seen {
    method: String,
    path: String,
    key: Option<String>,
    body: Value,
}

#[derive(Default)]
struct State {
    folders: Vec<Value>,
    devices: Vec<Value>,
    statuses: HashMap<String, Value>,
    connections: Value,
    seen: Vec<Seen>,
    broken: Option<(u16, String)>,
    lose_write_reply: bool,
    expected_intent: Option<PathBuf>,
}

struct Fake {
    url: String,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

fn route(state: &mut State, method: &str, path: &str, body: &Value) -> (u16, String) {
    if let Some((code, text)) = &state.broken {
        return (*code, text.clone());
    }
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let parts: Vec<String> = path.trim_matches('/').split('/').map(decode).collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let ok = |value: Value| (200, value.to_string());
    match (method, parts.as_slice()) {
        ("GET", ["rest", "config", "folders"]) => ok(Value::Array(state.folders.clone())),
        ("GET", ["rest", "config", "devices"]) => ok(Value::Array(state.devices.clone())),
        ("GET", ["rest", "config", "defaults", "folder"]) => ok(
            json!({"type": "sendreceive", "rescanIntervalS": 3600, "devices": [
                {"deviceID": dev('A'), "introducedBy": dev('C'), "encryptionPassword": ""}
            ]}),
        ),
        ("GET", ["rest", "config", "defaults", "device"]) => ok(json!({"compression": "metadata"})),
        ("GET", ["rest", "system", "status"]) => ok(json!({"myID": dev('A')})),
        ("GET", ["rest", "svc", "deviceid"]) => {
            let raw = decode(query.strip_prefix("id=").unwrap());
            let compact = raw
                .to_ascii_uppercase()
                .replace('0', "O")
                .replace('1', "I")
                .replace('8', "B")
                .replace([' ', '-'], "");
            // Serve the known test IDs and the legacy spelling used below.
            if compact == LEGACY_B {
                ok(json!({"id": dev('B')}))
            } else if let Some(id) = ['A', 'B', 'C', 'D']
                .into_iter()
                .map(dev)
                .find(|id| id.replace('-', "") == compact)
            {
                ok(json!({"id": id}))
            } else if compact.is_empty() {
                ok(json!({"id": ""}))
            } else if compact.len() == 56 {
                ok(json!({"error": format!("{compact:?}: check digit incorrect")}))
            } else {
                ok(json!({"error": format!("{raw:?}: device ID invalid: incorrect length")}))
            }
        }
        ("GET", ["rest", "db", "completion"]) => {
            let (folder, id) = query.split_once("&device=").unwrap();
            let folder = decode(folder.strip_prefix("folder=").unwrap());
            let id = decode(id);
            ok(state
                .statuses
                .get(&format!("{folder}/{id}"))
                .cloned()
                .unwrap_or_else(|| {
                    json!({
                        "completion": 100, "needBytes": 0, "needItems": 0,
                        "needDeletes": 0, "remoteState": "valid"
                    })
                }))
        }
        ("GET", ["rest", "system", "connections"]) => ok(state.connections.clone()),
        ("GET", ["rest", "db", "status"]) => {
            let id = decode(query.strip_prefix("folder=").unwrap_or_default());
            match state.statuses.get(&id) {
                Some(status) => ok(status.clone()),
                None => (500, "folder not found".into()),
            }
        }
        ("POST", ["rest", "config", "folders"]) => {
            state.folders.push(body.clone());
            (200, String::new())
        }
        ("POST", ["rest", "config", "devices"]) => {
            state.devices.push(body.clone());
            (200, String::new())
        }
        ("PATCH", ["rest", "config", "folders", id]) => {
            let folder = state.folders.iter_mut().find(|f| f["id"] == *id).unwrap();
            for (key, value) in body.as_object().unwrap() {
                folder[key] = value.clone();
            }
            (200, String::new())
        }
        ("DELETE", ["rest", "config", "folders", id]) => {
            state.folders.retain(|f| f["id"] != *id);
            (200, String::new())
        }
        ("DELETE", ["rest", "config", "devices", id]) => {
            state.devices.retain(|d| d["deviceID"] != *id);
            (200, String::new())
        }
        _ => (404, "no such endpoint".into()),
    }
}

fn serve_one(stream: TcpStream, state: &Mutex<State>) {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut words = line.split_whitespace();
    let method = words.next().unwrap().to_owned();
    let path = words.next().unwrap().to_owned();
    let mut length = 0;
    let mut key = None;
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        if header == "\r\n" || header.is_empty() {
            break;
        }
        let (name, value) = header.split_once(':').unwrap();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().unwrap(),
            "x-api-key" => key = Some(value.trim().to_owned()),
            _ => {}
        }
    }
    let mut raw = vec![0; length];
    reader.read_exact(&mut raw).unwrap();
    let body = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap()
    };
    let mut state = state.lock().unwrap();
    if matches!(method.as_str(), "POST" | "PATCH" | "DELETE")
        && let Some(path) = &state.expected_intent
    {
        assert!(matches!(
            read_record::<Job>(path).unwrap().unwrap().state,
            JobState::Pending(_)
        ));
    }
    let (code, text) = if key.as_deref() == Some(KEY) {
        route(&mut state, &method, &path, &body)
    } else {
        (403, "CSRF Error".into())
    };
    let lose_reply = matches!(method.as_str(), "POST" | "PATCH" | "DELETE")
        && std::mem::take(&mut state.lose_write_reply);
    state.seen.push(Seen {
        method,
        path,
        key,
        body,
    });
    drop(state);
    if lose_reply {
        return;
    }
    let _ = write!(
        writer,
        "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
}

impl Fake {
    fn new() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State {
            connections: json!({"connections": {}}),
            ..State::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let handle = {
            let (state, stop) = (state.clone(), stop.clone());
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            stream.set_nonblocking(false).unwrap();
                            serve_one(stream, &state);
                        }
                        Err(_) => thread::sleep(Duration::from_millis(2)),
                    }
                }
            })
        };
        Self {
            url,
            state,
            stop,
            handle: Some(handle),
        }
    }

    fn with(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state.lock().unwrap());
    }

    fn count(&self, method: &str) -> usize {
        let state = self.state.lock().unwrap();
        state.seen.iter().filter(|s| s.method == method).count()
    }

    fn writes(&self) -> usize {
        self.count("POST") + self.count("PATCH") + self.count("DELETE")
    }

    fn last(&self, method: &str) -> (String, Value) {
        let state = self.state.lock().unwrap();
        let seen = state
            .seen
            .iter()
            .rev()
            .find(|s| s.method == method)
            .unwrap();
        (seen.path.clone(), seen.body.clone())
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            handle.join().unwrap();
        }
    }
}

struct Scratch {
    ctx: TestCtx<Response>,
    fake: Fake,
}

fn unique_dir(prefix: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => return path,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("create test folder: {error}"),
        }
    }
}

impl Scratch {
    fn new() -> Self {
        let root = unique_dir("au-syncer");
        let fake = Fake::new();
        fs::write(root.join("key"), format!("{KEY}\n")).unwrap();
        let ctx = TestCtx::new(root.join("data"))
            .with_setting("api_url", &fake.url)
            .with_setting(
                "api_key_command",
                &format!("cat {}", root.join("key").display()),
            );
        Self { ctx, fake }
    }

    fn root(&self) -> PathBuf {
        self.ctx.data_dir.parent().unwrap().to_path_buf()
    }

    fn run(&mut self, request: Request) -> Result<Response, Error> {
        run(request, &mut self.ctx)
    }

    fn jobs(&self) -> PathBuf {
        self.ctx.data_dir.join("jobs")
    }

    fn records(&self) -> usize {
        fs::read_dir(self.jobs())
            .map(|entries| {
                entries
                    .filter(|e| is_record(e.as_ref().unwrap().file_name().to_str().unwrap()))
                    .count()
            })
            .unwrap_or(0)
    }

    fn logged(&self, level: Level, part: &str) -> bool {
        self.ctx
            .logs
            .iter()
            .any(|line| line.level == level && line.message.contains(part))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.root());
    }
}

fn folder(id: &str, path: &str, devices: &[String]) -> Value {
    json!({
        "id": id, "label": format!("{id} label"), "path": path,
        "devices": devices.iter().map(|d| json!({"deviceID": d, "introducedBy": ""})).collect::<Vec<_>>(),
    })
}

fn device(id: &str, name: &str) -> Value {
    json!({"deviceID": id, "name": name})
}

fn seeded() -> Scratch {
    let scratch = Scratch::new();
    scratch.fake.with(|s| {
        s.devices = vec![device(&dev('A'), "this"), device(&dev('B'), "phone")];
        s.folders = vec![
            folder("docs", "/srv/docs", &[dev('A'), dev('B')]),
            folder("photos", "/srv/photos", &[dev('A')]),
        ];
    });
    scratch
}

fn err_text(result: Result<Response, Error>) -> String {
    result.unwrap_err().to_string()
}

#[test]
fn list_reports_folders_with_devices_and_devices() {
    let mut s = seeded();
    let got = s.run(Request::List).unwrap();
    assert_eq!(
        got,
        Response::Listed {
            folders: vec![
                FolderInfo {
                    id: "docs".into(),
                    label: "docs label".into(),
                    path: "/srv/docs".into(),
                    devices: vec![dev('A'), dev('B')],
                },
                FolderInfo {
                    id: "photos".into(),
                    label: "photos label".into(),
                    path: "/srv/photos".into(),
                    devices: vec![dev('A')],
                },
            ],
            devices: vec![
                DeviceInfo {
                    id: dev('A'),
                    name: "this".into()
                },
                DeviceInfo {
                    id: dev('B'),
                    name: "phone".into()
                },
            ],
        }
    );
    assert!(s.ctx.progress_calls > 0);
    let state = s.fake.state.lock().unwrap();
    assert!(state.seen.iter().all(|r| r.key.as_deref() == Some(KEY)));
}

#[test]
fn status_reports_every_folder() {
    let mut s = seeded();
    s.fake.with(|st| {
        st.statuses.insert(
            "docs".into(),
            json!({"state": "idle", "globalBytes": 1000, "inSyncBytes": 1000, "needBytes": 0, "needFiles": 0, "needTotalItems": 0, "errors": 9, "pullErrors": 0}),
        );
        st.statuses.insert(
            "photos".into(),
            json!({"state": "syncing", "globalBytes": 400, "inSyncBytes": 100, "needBytes": 300, "needFiles": 3, "needTotalItems": 3, "errors": 1, "pullErrors": 2}),
        );
        st.connections = json!({"connections": {dev('B'): {"connected": true}, dev('A'): {"connected": false}}});
    });
    let Response::Status {
        folders, warnings, ..
    } = s.run(Request::Status { folder: None }).unwrap()
    else {
        panic!("wrong response");
    };
    assert!(warnings.is_empty());
    assert_eq!(folders.len(), 2);
    let docs = &folders[0];
    assert_eq!(
        (docs.state.as_str(), docs.in_sync, docs.completion_percent),
        ("idle", true, 100)
    );
    assert_eq!(
        docs.devices,
        vec![DeviceState {
            id: dev('B'),
            name: "phone".into(),
            connected: true,
            has_everything: Some(true),
        },]
    );
    let photos = &folders[1];
    assert!(!photos.in_sync);
    assert_eq!(photos.completion_percent, 25);
    assert_eq!(
        (
            photos.global_bytes,
            photos.in_sync_bytes,
            photos.need_bytes,
            photos.need_files,
            photos.errors
        ),
        (400, 100, 300, 3, 2)
    );
    assert_eq!(photos.path, "/srv/photos");
}

#[test]
fn status_of_an_idle_folder_with_needs_is_not_in_sync() {
    let mut s = seeded();
    s.fake.with(|st| {
        st.statuses.insert(
            "docs".into(),
            json!({"state": "idle", "globalBytes": 0, "inSyncBytes": 0, "needBytes": 0, "needFiles": 0, "needTotalItems": 1, "pullErrors": 0}),
        );
    });
    let Response::Status { folders, .. } = s
        .run(Request::Status {
            folder: Some("docs".into()),
        })
        .unwrap()
    else {
        panic!("wrong response");
    };
    assert_eq!(folders.len(), 1);
    assert!(!folders[0].in_sync);
    assert_eq!(folders[0].completion_percent, 100);
}

#[test]
fn status_of_one_folder_and_errors() {
    let mut s = seeded();
    s.fake.with(|st| {
        st.statuses.insert("photos".into(), idle_status());
    });
    let Response::Status { folders, .. } = s
        .run(Request::Status {
            folder: Some("photos".into()),
        })
        .unwrap()
    else {
        panic!("wrong response");
    };
    assert_eq!(folders.len(), 1);
    assert_eq!(folders[0].id, "photos");
    assert!(
        err_text(s.run(Request::Status {
            folder: Some("nope".into())
        }))
        .contains("does not exist")
    );
    // A folder whose status cannot be read is an error when asked for by name.
    assert!(
        err_text(s.run(Request::Status {
            folder: Some("docs".into())
        }))
        .contains("500")
    );
}

#[test]
fn status_skips_an_unreadable_folder_and_warns() {
    let mut s = seeded();
    s.fake.with(|st| {
        st.statuses.insert("photos".into(), idle_status());
    });
    let Response::Status {
        folders, warnings, ..
    } = s.run(Request::Status { folder: None }).unwrap()
    else {
        panic!("wrong response");
    };
    assert_eq!(folders.len(), 1);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("docs"));
    assert!(s.logged(Level::Yellow, "docs"));
}

#[test]
fn status_folder_id_is_percent_encoded() {
    let mut s = Scratch::new();
    s.fake.with(|st| {
        st.folders = vec![folder("a b/c", "/x", &[])];
        st.statuses.insert("a b/c".into(), idle_status());
    });
    s.run(Request::Status { folder: None }).unwrap();
    let state = s.fake.state.lock().unwrap();
    assert!(
        state
            .seen
            .iter()
            .any(|r| r.path == "/rest/db/status?folder=a%20b%2Fc")
    );
}

fn idle_status() -> Value {
    json!({
        "state": "idle", "globalBytes": 0, "inSyncBytes": 0,
        "needBytes": 0, "needFiles": 0, "needTotalItems": 0, "pullErrors": 0
    })
}

fn conflict_tree(root: &Path) {
    fs::create_dir_all(root.join("sub/deeper")).unwrap();
    fs::create_dir_all(root.join(".stfolder")).unwrap();
    fs::create_dir_all(root.join(".stversions")).unwrap();
    fs::write(root.join("a.txt"), "").unwrap();
    fs::write(root.join("a.sync-conflict-fake.txt"), "").unwrap();
    fs::write(root.join("a.sync-conflict-20261203-101500-AAAAAAA.txt"), "").unwrap();
    fs::write(
        root.join("sub/deeper/b.sync-conflict-20261203-101501-BBBBBBB.md"),
        "",
    )
    .unwrap();
    fs::write(
        root.join(".stfolder/x.sync-conflict-20261203-101500-AAAAAAA"),
        "",
    )
    .unwrap();
    fs::write(
        root.join(".stversions/y.sync-conflict-20261203-101500-AAAAAAA"),
        "",
    )
    .unwrap();
}

#[test]
fn conflicts_are_found_in_every_folder() {
    let mut s = Scratch::new();
    let one = s.root().join("one");
    let two = s.root().join("two");
    conflict_tree(&one);
    fs::create_dir_all(&two).unwrap();
    fs::write(two.join("clean.txt"), "").unwrap();
    let missing = s.root().join("missing");
    s.fake.with(|st| {
        st.folders = vec![
            folder("one", one.to_str().unwrap(), &[]),
            folder("two", two.to_str().unwrap(), &[]),
            folder("gone", missing.to_str().unwrap(), &[]),
        ];
    });
    let Response::Conflicts {
        conflicts,
        warnings,
    } = s.run(Request::Conflicts { folder: None }).unwrap()
    else {
        panic!("wrong response");
    };
    let paths: Vec<_> = conflicts
        .iter()
        .map(|c| {
            (
                c.folder.as_str(),
                c.path
                    .strip_prefix(one.to_str().unwrap())
                    .unwrap()
                    .to_owned(),
            )
        })
        .collect();
    assert_eq!(
        paths,
        vec![
            (
                "one",
                "/a.sync-conflict-20261203-101500-AAAAAAA.txt".to_owned()
            ),
            (
                "one",
                "/sub/deeper/b.sync-conflict-20261203-101501-BBBBBBB.md".to_owned()
            ),
        ]
    );
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("gone") || warnings[0].contains("missing"));
    assert!(s.logged(Level::Yellow, "missing"));
    assert!(s.ctx.progress_calls > 0);
}

#[test]
fn conflicts_of_one_folder_and_unknown_folder() {
    let mut s = Scratch::new();
    let one = s.root().join("one");
    let two = s.root().join("two");
    conflict_tree(&one);
    conflict_tree(&two);
    s.fake.with(|st| {
        st.folders = vec![
            folder("one", one.to_str().unwrap(), &[]),
            folder("two", two.to_str().unwrap(), &[]),
        ];
    });
    let Response::Conflicts { conflicts, .. } = s
        .run(Request::Conflicts {
            folder: Some("two".into()),
        })
        .unwrap()
    else {
        panic!("wrong response");
    };
    assert_eq!(conflicts.len(), 2);
    assert!(conflicts.iter().all(|c| c.folder == "two"));
    assert!(
        err_text(s.run(Request::Conflicts {
            folder: Some("x".into())
        }))
        .contains("does not exist")
    );
}

#[test]
fn conflicts_with_a_relative_path_warn() {
    let mut s = Scratch::new();
    s.fake
        .with(|st| st.folders = vec![folder("odd", "relative/dir", &[])]);
    let Response::Conflicts {
        conflicts,
        warnings,
    } = s.run(Request::Conflicts { folder: None }).unwrap()
    else {
        panic!("wrong response");
    };
    assert!(conflicts.is_empty());
    assert_eq!(warnings.len(), 1);
}

#[test]
fn conflicts_stop_when_asked() {
    let mut s = Scratch::new();
    let one = s.root().join("one");
    conflict_tree(&one);
    s.fake
        .with(|st| st.folders = vec![folder("one", one.to_str().unwrap(), &[])]);
    s.ctx.stop_after_emits = Some(0);
    assert!(matches!(
        s.run(Request::Conflicts { folder: None }),
        Err(Error::Stopped)
    ));
}

#[test]
fn status_stops_when_asked() {
    let mut s = seeded();
    s.ctx.stop_after_emits = Some(0);
    assert!(matches!(
        s.run(Request::Status { folder: None }),
        Err(Error::Stopped)
    ));
}

#[test]
fn conflicts_expand_a_home_path() {
    assert_eq!(expand("/a/b"), Some(PathBuf::from("/a/b")));
    assert_eq!(expand("rel"), None);
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        assert_eq!(expand("~/Sync"), Some(Path::new(&home).join("Sync")));
        assert_eq!(expand("~"), Some(PathBuf::from(&home)));
    }
}

fn add_folder(id: &str, path: &str, label: Option<&str>, devices: &[String]) -> Request {
    Request::AddFolder {
        id: id.into(),
        path: path.into(),
        label: label.map(Into::into),
        devices: devices.to_vec(),
    }
}

#[test]
fn add_folder_posts_defaults_with_our_fields() {
    let mut s = seeded();
    let got = s
        .run(add_folder(
            "music",
            "/srv/music",
            Some("Music"),
            &[dev('B'), dev('B')],
        ))
        .unwrap();
    assert_eq!(got, Response::FolderAdded { id: "music".into() });
    let (path, body) = s.fake.last("POST");
    assert_eq!(path, "/rest/config/folders");
    assert_eq!(body["id"], "music");
    assert_eq!(body["label"], "Music");
    assert_eq!(body["path"], "/srv/music");
    assert_eq!(body["type"], "sendreceive");
    assert_eq!(
        body["devices"],
        json!([
            {"deviceID": dev('A'), "introducedBy": dev('C'), "encryptionPassword": ""},
            {"deviceID": dev('B')}
        ])
    );
    assert!(s.logged(Level::Info, "music"));
    assert_eq!(s.records(), 1);
}

#[test]
fn add_folder_label_defaults_to_the_id_and_lowercase_devices_are_accepted() {
    let mut s = seeded();
    s.run(add_folder(
        "music",
        "~/Music",
        None,
        &[dev('B').to_lowercase()],
    ))
    .unwrap();
    let (_, body) = s.fake.last("POST");
    assert_eq!(body["label"], "music");
    assert_eq!(body["path"], "~/Music");
    assert_eq!(body["devices"][1]["deviceID"], dev('B'));
}

#[test]
fn add_folder_errors() {
    let mut s = seeded();
    assert!(err_text(s.run(add_folder("docs", "/x", None, &[]))).contains("already exists"));
    assert!(err_text(s.run(add_folder("new", "/x", None, &[dev('C')]))).contains("does not exist"));
    assert!(err_text(s.run(add_folder("", "/x", None, &[]))).contains("invalid argument"));
    assert!(err_text(s.run(add_folder("new", "relative", None, &[]))).contains("invalid argument"));
    assert!(err_text(s.run(add_folder("new", "", None, &[]))).contains("invalid argument"));
    assert!(
        err_text(s.run(add_folder("new", "/x", Some("a\nb"), &[]))).contains("invalid argument")
    );
    assert!(
        err_text(s.run(add_folder("new", "/x", None, &["nope".into()])))
            .contains("invalid argument")
    );
    assert_eq!(s.fake.writes(), 0);
    assert_eq!(s.records(), 0);
}

#[test]
fn remove_folder_deletes_it() {
    let mut s = seeded();
    let got = s
        .run(Request::RemoveFolder {
            id: "photos".into(),
        })
        .unwrap();
    assert_eq!(
        got,
        Response::FolderRemoved {
            id: "photos".into()
        }
    );
    assert_eq!(s.fake.last("DELETE").0, "/rest/config/folders/photos");
    assert_eq!(s.fake.state.lock().unwrap().folders.len(), 1);
    s.ctx.job_id = "again".into();
    assert!(
        err_text(s.run(Request::RemoveFolder {
            id: "photos".into()
        }))
        .contains("does not exist")
    );
    assert!(
        err_text(s.run(Request::RemoveFolder { id: String::new() })).contains("invalid argument")
    );
    assert_eq!(s.fake.count("DELETE"), 1);
}

#[test]
fn add_device_posts_defaults_with_our_fields() {
    let mut s = seeded();
    let got = s
        .run(Request::AddDevice {
            id: dev('C'),
            name: "laptop".into(),
        })
        .unwrap();
    assert_eq!(got, Response::DeviceAdded { id: dev('C') });
    let (path, body) = s.fake.last("POST");
    assert_eq!(path, "/rest/config/devices");
    assert_eq!(body["deviceID"], dev('C'));
    assert_eq!(body["name"], "laptop");
    assert_eq!(body["compression"], "metadata");
}

#[test]
fn add_device_errors() {
    let mut s = seeded();
    let add = |id: String, name: &str| Request::AddDevice {
        id,
        name: name.into(),
    };
    assert!(err_text(s.run(add(dev('B'), "x"))).contains("already exists"));
    assert!(err_text(s.run(add("bad".into(), "x"))).contains("invalid argument"));
    assert!(err_text(s.run(add(format!("{}1", &dev('C')[1..]), "x"))).contains("invalid argument"));
    assert!(err_text(s.run(add(dev('C'), ""))).contains("invalid argument"));
    assert_eq!(s.fake.writes(), 0);
}

#[test]
fn remove_device_deletes_it() {
    let mut s = seeded();
    let got = s.run(Request::RemoveDevice { id: dev('B') }).unwrap();
    assert_eq!(got, Response::DeviceRemoved { id: dev('B') });
    assert_eq!(
        s.fake.last("DELETE").0,
        format!("/rest/config/devices/{}", dev('B'))
    );
    s.ctx.job_id = "again".into();
    assert!(err_text(s.run(Request::RemoveDevice { id: dev('B') })).contains("does not exist"));
    assert!(err_text(s.run(Request::RemoveDevice { id: "x".into() })).contains("invalid argument"));
}

#[test]
fn share_adds_the_device_and_keeps_existing_entries() {
    let mut s = seeded();
    let got = s
        .run(Request::Share {
            folder: "photos".into(),
            device: dev('B'),
        })
        .unwrap();
    assert_eq!(
        got,
        Response::Shared {
            folder: "photos".into(),
            device: dev('B')
        }
    );
    let (path, body) = s.fake.last("PATCH");
    assert_eq!(path, "/rest/config/folders/photos");
    assert_eq!(
        body["devices"],
        json!([{"deviceID": dev('A'), "introducedBy": ""}, {"deviceID": dev('B')}])
    );
    assert!(s.logged(Level::Info, "Shared"));
}

#[test]
fn share_twice_is_one_change() {
    let mut s = seeded();
    let request = || Request::Share {
        folder: "docs".into(),
        device: dev('B'),
    };
    assert_eq!(
        s.run(request()).unwrap(),
        Response::Shared {
            folder: "docs".into(),
            device: dev('B')
        }
    );
    assert_eq!(s.fake.count("PATCH"), 0);
}

#[test]
fn share_errors() {
    let mut s = seeded();
    let share = |f: &str, d: String| Request::Share {
        folder: f.into(),
        device: d,
    };
    assert!(err_text(s.run(share("nope", dev('B')))).contains("does not exist"));
    assert!(err_text(s.run(share("docs", dev('C')))).contains("does not exist"));
    assert!(err_text(s.run(share("docs", "bad".into()))).contains("invalid argument"));
    assert_eq!(s.fake.writes(), 0);
}

#[test]
fn unshare_removes_only_that_device() {
    let mut s = seeded();
    let got = s
        .run(Request::Unshare {
            folder: "docs".into(),
            device: dev('B'),
        })
        .unwrap();
    assert_eq!(
        got,
        Response::Unshared {
            folder: "docs".into(),
            device: dev('B')
        }
    );
    let (_, body) = s.fake.last("PATCH");
    assert_eq!(
        body["devices"],
        json!([{"deviceID": dev('A'), "introducedBy": ""}])
    );
    // Already not shared: nothing more to change.
    s.run(Request::Unshare {
        folder: "docs".into(),
        device: dev('B'),
    })
    .unwrap();
    assert_eq!(s.fake.count("PATCH"), 1);
}

#[test]
fn unshare_errors() {
    let mut s = seeded();
    assert!(
        err_text(s.run(Request::Unshare {
            folder: "nope".into(),
            device: dev('B')
        }))
        .contains("does not exist")
    );
    assert!(
        err_text(s.run(Request::Unshare {
            folder: "docs".into(),
            device: "bad".into()
        }))
        .contains("invalid argument")
    );
}

#[test]
fn a_repeated_job_id_changes_nothing_twice() {
    let requests = [
        add_folder("music", "/srv/music", None, &[dev('B')]),
        Request::RemoveFolder {
            id: "photos".into(),
        },
        Request::AddDevice {
            id: dev('C'),
            name: "laptop".into(),
        },
        Request::RemoveDevice { id: dev('B') },
        Request::Share {
            folder: "photos".into(),
            device: dev('B'),
        },
        Request::Unshare {
            folder: "docs".into(),
            device: dev('B'),
        },
    ];
    for request in requests {
        let mut s = seeded();
        s.ctx.job_id = "same-job".into();
        let first = s.run(request.clone()).unwrap();
        let writes = s.fake.writes();
        assert_eq!(writes, 1, "{request:?}");
        // The retry gets the same reply without Syncthing, the key, or the settings being asked.
        s.ctx
            .settings
            .insert("api_key_command".into(), "false".into());
        s.ctx
            .settings
            .insert("api_url".into(), "http://127.0.0.1:1".into());
        let second = s.run(request.clone()).unwrap();
        assert_eq!(first, second, "{request:?}");
        assert_eq!(s.fake.writes(), writes, "{request:?}");
        assert_eq!(s.records(), 1);
    }
}

#[test]
fn a_different_job_id_acts_again() {
    let mut s = seeded();
    s.ctx.job_id = "one".into();
    s.run(Request::Share {
        folder: "photos".into(),
        device: dev('B'),
    })
    .unwrap();
    s.ctx.job_id = "two".into();
    s.run(Request::Unshare {
        folder: "photos".into(),
        device: dev('B'),
    })
    .unwrap();
    assert_eq!(s.fake.count("PATCH"), 2);
    assert_eq!(s.records(), 2);
}

#[test]
fn a_failed_change_leaves_no_record_and_can_be_retried() {
    let mut s = seeded();
    s.ctx.job_id = "retry".into();
    s.fake.with(|st| st.broken = Some((500, "boom".into())));
    assert!(err_text(s.run(Request::RemoveFolder { id: "docs".into() })).contains("500"));
    assert_eq!(s.records(), 0);
    s.fake.with(|st| st.broken = None);
    s.run(Request::RemoveFolder { id: "docs".into() }).unwrap();
    assert_eq!(s.fake.count("DELETE"), 1);
}

#[test]
fn reading_commands_are_never_replayed() {
    let mut s = seeded();
    s.ctx.job_id = "same".into();
    let Response::Listed { folders, .. } = s.run(Request::List).unwrap() else {
        panic!("wrong response");
    };
    assert_eq!(folders.len(), 2);
    s.fake.with(|st| drop(st.folders.pop()));
    let Response::Listed { folders, .. } = s.run(Request::List).unwrap() else {
        panic!("wrong response");
    };
    assert_eq!(folders.len(), 1);
    s.fake.with(|st| {
        st.statuses.insert("docs".into(), idle_status());
    });
    s.run(Request::Status { folder: None }).unwrap();
    s.run(Request::Conflicts { folder: None }).unwrap();
    assert_eq!(s.records(), 0);
}

#[test]
fn a_corrupt_record_is_an_error() {
    let mut s = seeded();
    s.ctx.job_id = "bad".into();
    fs::create_dir_all(s.jobs()).unwrap();
    fs::write(s.jobs().join(record_key("bad")), "not json").unwrap();
    assert!(matches!(
        s.run(Request::RemoveFolder { id: "docs".into() }),
        Err(Error::InvalidRecord)
    ));
    assert_eq!(s.fake.writes(), 0);
}

#[test]
fn changes_stop_before_acting() {
    let mut s = seeded();
    s.ctx.stop_after_emits = Some(0);
    assert!(matches!(
        s.run(Request::RemoveFolder { id: "docs".into() }),
        Err(Error::Stopped)
    ));
    assert_eq!(s.fake.writes(), 0);
    assert_eq!(s.records(), 0);
}

fn age(path: &Path, seconds: u64) {
    let file = File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(seconds))
        .unwrap();
}

#[test]
fn old_temp_files_are_removed_and_logged() {
    let mut s = seeded();
    fs::create_dir_all(s.jobs()).unwrap();
    let old_data = s.ctx.data_dir.join(".thing.tmp-1");
    let old_job = s.jobs().join(".job-aa.tmp-9-9");
    let fresh = s.ctx.data_dir.join(".fresh.tmp-2");
    let other = s.ctx.data_dir.join("keep.txt");
    let odd = s.ctx.data_dir.join(".notatemp");
    for path in [&old_data, &old_job, &fresh, &other, &odd] {
        fs::write(path, "x").unwrap();
    }
    age(&old_data, 3_700);
    age(&old_job, 3_700);
    age(&other, 3_700);
    age(&odd, 3_700);
    s.run(Request::List).unwrap();
    assert!(!old_data.exists());
    assert!(!old_job.exists());
    assert!(fresh.exists() && other.exists() && odd.exists());
    let infos = s
        .ctx
        .logs
        .iter()
        .filter(|l| l.level == Level::Info && l.message.contains("Removed old temp file"))
        .count();
    assert_eq!(infos, 2);
}

#[test]
fn old_job_records_are_pruned_by_the_setting() {
    let mut s = seeded();
    fs::create_dir_all(s.jobs()).unwrap();
    let old = s.jobs().join(record_key("old"));
    let recent = s.jobs().join(record_key("recent"));
    let stranger = s.jobs().join("keep.txt");
    for path in [&old, &recent, &stranger] {
        fs::write(path, "{}").unwrap();
    }
    age(&old, 3 * 86_400 + 60);
    age(&stranger, 30 * 86_400);
    age(&recent, 86_400);
    s.ctx.settings.insert("job_memory_days".into(), "3".into());
    s.run(Request::List).unwrap();
    assert!(!old.exists());
    assert!(recent.exists() && stranger.exists());
    s.ctx.settings.insert("job_memory_days".into(), "0".into());
    s.run(Request::List).unwrap();
    assert!(!recent.exists());
}

#[test]
fn bad_settings_are_errors() {
    for (name, value) in [
        ("api_url", ""),
        ("api_url", "ftp://127.0.0.1:8384"),
        ("api_url", "127.0.0.1:8384"),
        ("api_url", "http://user:pw@127.0.0.1:8384"),
        ("api_url", "http://127.0.0.1:8384/rest"),
        ("api_url", "http://127.0.0.1:8384/?a=b"),
        ("api_url", "http://127.0.0.1:8384/#x"),
        ("api_key_command", ""),
        ("api_key_command", "   "),
        ("request_timeout_seconds", "0"),
        ("request_timeout_seconds", "soon"),
        ("request_timeout_seconds", "18446744073709551615"),
        ("job_memory_days", "-1"),
        ("job_memory_days", "many"),
        ("job_memory_days", "18446744073709551615"),
    ] {
        let mut s = seeded();
        s.ctx.settings.insert(name.into(), value.into());
        let text = err_text(s.run(Request::List));
        assert!(
            text.contains(&format!("invalid setting {name}")),
            "{name}={value}: {text}"
        );
        assert_eq!(s.fake.state.lock().unwrap().seen.len(), 0);
    }
}

#[test]
fn defaults_are_used_when_settings_are_missing() {
    let ctx: TestCtx<Response> = TestCtx::new(unique_dir("au-syncer-defaults").join("data"));
    let settings = Settings::read(&ctx).unwrap();
    assert_eq!(settings.api_url, "http://127.0.0.1:8384");
    assert_eq!(
        settings.key_command,
        "secret-tool lookup application syncthing"
    );
    assert_eq!(settings.timeout, Duration::from_secs(15));
    assert_eq!(settings.retention, Duration::from_secs(7 * 86_400));
    let _ = fs::remove_dir_all(ctx.data_dir.parent().unwrap());
}

#[test]
fn api_url_may_end_with_a_slash_or_use_https() {
    assert_eq!(
        web_base("http://127.0.0.1:8384/").unwrap(),
        "http://127.0.0.1:8384"
    );
    assert_eq!(
        web_base("https://example.org").unwrap(),
        "https://example.org"
    );
    assert_eq!(web_base("http://[::1]:8384").unwrap(), "http://[::1]:8384");
}

#[test]
fn the_key_comes_from_the_command_and_is_never_logged_or_in_errors() {
    let mut s = seeded();
    s.run(Request::List).unwrap();
    s.fake
        .with(|st| st.broken = Some((500, format!("reflected {KEY}"))));
    let text = err_text(s.run(Request::List));
    assert!(!text.contains(KEY));
    assert!(s.ctx.logs.iter().all(|l| !l.message.contains(KEY)));
    // A wrong key is refused by the API; the key is not repeated back.
    fs::write(s.root().join("key"), "other-key").unwrap();
    s.fake.with(|st| st.broken = None);
    let text = err_text(s.run(Request::List));
    assert!(text.contains("403"));
    assert!(!text.contains("other-key"));
}

#[test]
fn key_command_failures_are_errors() {
    for command in [
        "false",
        "true",
        "no-such-program-for-syncer-tests",
        "cat /no/such/file/for/syncer",
    ] {
        let mut s = seeded();
        s.ctx
            .settings
            .insert("api_key_command".into(), command.into());
        let text = err_text(s.run(Request::List));
        assert!(text.contains("API key"), "{command}: {text}");
        assert_eq!(s.fake.state.lock().unwrap().seen.len(), 0);
    }
}

#[test]
fn a_key_with_control_characters_is_refused() {
    let mut s = seeded();
    fs::write(s.root().join("key"), "a\nb").unwrap();
    assert!(err_text(s.run(Request::List)).contains("API key"));
}

#[test]
fn a_hanging_key_command_times_out() {
    let mut s = seeded();
    s.ctx
        .settings
        .insert("api_key_command".into(), "sleep 30".into());
    s.ctx
        .settings
        .insert("request_timeout_seconds".into(), "1".into());
    let started = std::time::Instant::now();
    assert!(err_text(s.run(Request::List)).contains("timed out"));
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn api_failures_are_errors() {
    let mut s = seeded();
    s.fake
        .with(|st| st.broken = Some((503, "starting up".into())));
    let text = err_text(s.run(Request::List));
    assert!(
        text.contains("503") && !text.contains("starting up"),
        "{text}"
    );

    s.fake.with(|st| st.broken = Some((200, "not json".into())));
    assert!(err_text(s.run(Request::List)).contains("unexpected Syncthing API reply"));
    s.fake.with(|st| st.broken = Some((200, "{}".into())));
    assert!(err_text(s.run(Request::List)).contains("unexpected Syncthing API reply"));
    s.fake
        .with(|st| st.broken = Some((200, r#"[{"label": "no id"}]"#.into())));
    assert!(err_text(s.run(Request::List)).contains("unexpected Syncthing API reply"));

    let mut down = seeded();
    let closed = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    down.ctx.settings.insert("api_url".into(), url);
    assert!(err_text(down.run(Request::List)).contains("request failed"));
}

#[test]
fn a_silent_api_times_out() {
    let mut s = seeded();
    let silent = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    s.ctx.settings.insert(
        "api_url".into(),
        format!("http://{}", silent.local_addr().unwrap()),
    );
    s.ctx
        .settings
        .insert("request_timeout_seconds".into(), "1".into());
    let started = std::time::Instant::now();
    assert!(err_text(s.run(Request::List)).contains("request failed"));
    assert!(started.elapsed() < Duration::from_secs(10));
    drop(silent);
}

#[test]
fn an_oversized_reply_is_refused() {
    let mut s = seeded();
    let big = format!("[\"{}\"]", "a".repeat(9 * 1024 * 1024));
    s.fake.with(|st| st.broken = Some((200, big)));
    assert!(err_text(s.run(Request::List)).contains("too large"));
}

#[test]
fn encode_keeps_safe_characters_only() {
    assert_eq!(encode("abc-1.2_3~"), "abc-1.2_3~");
    assert_eq!(encode("a b/c?é"), "a%20b%2Fc%3F%C3%A9");
}

#[test]
fn every_error_has_a_message_and_sources_are_kept() {
    use std::error::Error as _;
    let errors = [
        Error::InvalidArgument("a".into()),
        Error::InvalidSetting {
            name: "n",
            value: "v".into(),
        },
        Error::AlreadyExists("a".into()),
        Error::NotFound("a".into()),
        Error::Key("a".into()),
        Error::Status(500),
        Error::InvalidReply("a"),
        Error::InvalidRecord,
        Error::Stopped,
        Error::Io(io::Error::other("disk")),
    ];
    for error in &errors {
        assert!(!error.to_string().is_empty());
    }
    assert!(errors[9].source().is_some());
    assert!(errors[0].source().is_none());
}

#[test]
fn requests_and_responses_round_trip_through_json() {
    let request = add_folder("a", "/b", Some("c"), &[dev('A')]);
    let text = serde_json::to_string(&request).unwrap();
    assert_eq!(serde_json::from_str::<Request>(&text).unwrap(), request);
    let response = Response::Shared {
        folder: "a".into(),
        device: dev('A'),
    };
    let text = serde_json::to_string(&response).unwrap();
    assert_eq!(serde_json::from_str::<Response>(&text).unwrap(), response);
}

#[test]
fn plain_http_requires_loopback() {
    for url in ["http://localhost:8384", "http://127.1.2.3", "http://[::1]"] {
        assert!(web_base(url).is_ok(), "{url}");
    }
    for url in [
        "http://example.org",
        "http://192.168.0.1",
        "http://localhost.example.org",
    ] {
        assert!(matches!(web_base(url), Err(Error::InsecureUrl)), "{url}");
    }
}

#[test]
fn enormous_timeout_settings_are_refused_before_running_the_command() {
    let ctx = TestCtx::<Response>::new("unused")
        .with_setting("request_timeout_seconds", &u64::MAX.to_string());
    assert!(matches!(
        Settings::read(&ctx),
        Err(Error::InvalidSetting {
            name: "request_timeout_seconds",
            ..
        })
    ));
    assert_eq!(api::read_key("printf key", Duration::MAX).unwrap(), "key");
}

#[test]
fn key_reader_refuses_excess_output_without_waiting_for_timeout() {
    let started = Instant::now();
    let error = api::read_key("head -c 1048576 /dev/zero", Duration::from_secs(10)).unwrap_err();
    assert!(error.to_string().contains("too much output"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn key_reader_times_out_when_a_descendant_holds_stdout_open() {
    let started = Instant::now();
    let error = api::read_key(
        "sh -c sleep${IFS}3&printf${IFS}key",
        Duration::from_millis(200),
    )
    .unwrap_err();
    assert!(error.to_string().contains("timed out"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn long_paths_and_documented_device_spellings_reach_syncthing() {
    let mut s = seeded();
    let part = "x".repeat(130);
    let path = format!("/{part}/{part}");
    let legacy_id = LEGACY_B.replace('B', "8");
    let spelling = format!("{}- {}", &legacy_id[..7], &legacy_id[7..]);
    // The service response is authoritative, including for a legacy ID with substitutions.
    s.run(add_folder(
        "music",
        &path,
        None,
        std::slice::from_ref(&spelling),
    ))
    .unwrap();
    let (_, body) = s.fake.last("POST");
    assert_eq!(body["path"], path);
    assert_eq!(body["devices"][1]["deviceID"], dev('B'));
    assert_eq!(
        s.fake
            .state
            .lock()
            .unwrap()
            .seen
            .iter()
            .filter(|r| { r.path == format!("/rest/svc/deviceid?id={}", encode(&spelling)) })
            .count(),
        1
    );
}

#[test]
fn counts_in_folder_status_are_required() {
    for field in [
        "globalBytes",
        "inSyncBytes",
        "needBytes",
        "needFiles",
        "needTotalItems",
        "pullErrors",
    ] {
        let mut reply = idle_status();
        reply.as_object_mut().unwrap().remove(field);
        let info = || folder_info(&folder("docs", "/x", &[])).unwrap();
        assert!(
            matches!(local_status(&reply, info()), Err(Error::InvalidReply(name)) if name == field)
        );
        reply[field] = json!("0");
        assert!(local_status(&reply, info()).is_err(), "{field}");
    }
}

#[test]
fn status_uses_peer_counts_even_at_one_hundred_percent() {
    let mut s = seeded();
    let request = Request::Status {
        folder: Some("docs".into()),
    };
    for (remote_state, need_items, need_deletes, expected) in [
        ("valid", json!(1), 0, Some(false)),
        ("valid", json!(0), 1, Some(false)),
        ("unknown", json!(0), 0, None),
        ("valid", json!("0"), 0, None),
    ] {
        s.fake.with(|st| {
            st.statuses.insert("docs".into(), idle_status());
            st.statuses.insert(
                format!("docs/{}", dev('B')),
                json!({
                    "completion": 100, "needBytes": 0, "needItems": need_items,
                    "needDeletes": need_deletes, "remoteState": remote_state
                }),
            );
        });
        let Response::Status {
            local_device_id,
            folders,
            warnings,
        } = s.run(request.clone()).unwrap()
        else {
            panic!("wrong response")
        };
        assert_eq!(local_device_id, dev('A'));
        assert!(folders[0].in_sync);
        assert_eq!(folders[0].devices.len(), 1);
        assert_eq!(folders[0].devices[0].has_everything, expected);
        assert_eq!(warnings.len(), usize::from(need_items.is_string()));
    }
}

#[test]
fn conflict_names_have_a_timestamp_and_short_device_id() {
    for name in [
        "plain.sync-conflict-20261203-101500-ABC2345",
        "a.tar.sync-conflict-20261203-101500-ABC2345.gz",
        ".sync-conflict-20261203-101500-ABC2345.gitignore",
    ] {
        assert!(is_conflict(name), "{name}");
    }
    for name in [
        "plain.sync-conflict-fake.txt",
        "plain.sync-conflict-20261203-10150-ABC2345",
        "plain.sync-conflict-20261203-101500-ABC2341",
        "plain.sync-conflict-20261203-101500-ABC2345-extra.txt",
        "plain.sync-conflict-20261203-101500-ABC2345.tar.gz",
    ] {
        assert!(!is_conflict(name), "{name}");
    }
}

#[test]
fn an_applied_change_with_a_lost_reply_is_recovered() {
    for request in [
        add_folder("music", "/srv/music", None, &[dev('B')]),
        Request::AddDevice {
            id: dev('C'),
            name: "laptop".into(),
        },
        Request::RemoveFolder {
            id: "photos".into(),
        },
        Request::RemoveDevice { id: dev('B') },
        Request::Share {
            folder: "photos".into(),
            device: dev('B'),
        },
        Request::Unshare {
            folder: "docs".into(),
            device: dev('B'),
        },
    ] {
        let mut s = seeded();
        let path = s.jobs().join(record_key(&s.ctx.job_id));
        s.fake.with(|st| {
            st.lose_write_reply = true;
            st.expected_intent = Some(path.clone());
        });
        assert!(s.run(request.clone()).is_err(), "{request:?}");
        let job = read_record::<Job>(&path).unwrap().unwrap();
        let JobState::Pending(plan) = job.state else {
            panic!("intent was not saved")
        };
        let reply = s.run(request).unwrap();
        assert_eq!(reply, plan.response);
        assert_eq!(s.fake.writes(), 1);
    }
}

#[test]
fn an_unapplied_intent_is_used_only_for_its_original_request() {
    let mut s = seeded();
    fs::create_dir_all(s.jobs()).unwrap();
    let request = add_folder("music", "/srv/music", None, &[]);
    let settings = Settings::read(&s.ctx).unwrap();
    let plan = plan_change(
        &Api::connect(&settings).unwrap(),
        &request,
        settings.api_url,
    )
    .unwrap();
    s.ctx.job_id = "long".repeat(1_000);
    let key = record_key(&s.ctx.job_id);
    assert_eq!(key.len(), record_key("short").len());
    save_record(&s.jobs().join(key), &request, JobState::Pending(plan)).unwrap();
    let different = add_folder("music", "/srv/other", None, &[]);
    assert!(matches!(s.run(different.clone()), Err(Error::JobMismatch)));
    assert_eq!(s.fake.writes(), 0);
    s.run(request).unwrap();
    assert!(matches!(s.run(different), Err(Error::JobMismatch)));
    assert!(matches!(s.run(Request::List), Err(Error::JobMismatch)));
    assert_eq!(s.fake.writes(), 1);
}

#[test]
fn replay_refuses_a_folder_with_different_settings() {
    let mut s = seeded();
    let request = add_folder("music", "/srv/music", None, &[]);
    s.fake.with(|st| st.lose_write_reply = true);
    assert!(s.run(request.clone()).is_err());
    s.fake
        .with(|st| st.folders.last_mut().unwrap()["rescanIntervalS"] = json!(99));
    assert!(matches!(s.run(request), Err(Error::ChangedSinceIntent)));
    assert_eq!(s.fake.writes(), 1);
}

#[test]
fn reads_old_job_records_and_requires_a_verifiable_request() {
    let root = unique_dir("au-syncer-legacy");
    let path = root.join(legacy_key("old"));
    for (reply, request, result) in [
        (
            Response::FolderRemoved { id: "docs".into() },
            Request::RemoveFolder { id: "docs".into() },
            true,
        ),
        (
            Response::FolderAdded { id: "docs".into() },
            add_folder("docs", "/x", None, &[]),
            false,
        ),
    ] {
        fs::write(&path, serde_json::to_vec(&reply).unwrap()).unwrap();
        if result {
            assert_eq!(legacy_record(&root, "old", &request).unwrap(), Some(reply));
        } else {
            assert!(matches!(
                legacy_record(&root, "old", &request),
                Err(Error::LegacyJob)
            ));
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn stopping_interrupts_a_wait_for_the_job_lock() {
    let root = unique_dir("au-syncer-lock");
    let mut ctx = TestCtx::<Response>::new(root.clone());
    let lock = lock_jobs(&root, &ctx, true).unwrap().unwrap();
    ctx.stop_after_emits = Some(0);
    assert!(matches!(lock_jobs(&root, &ctx, true), Err(Error::Stopped)));
    drop(lock);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn paths_can_exceed_one_component_limit() {
    let part = "x".repeat(130);
    assert!(valid_path(&format!("/{part}/{part}")).is_ok());
    assert!(valid_path("/bad\0path").is_err());
}

#[test]
fn replay_accepts_syncthing_folder_member_order_and_zero_fields() {
    let wanted = json!({"path": "/music", "devices": [
        {"deviceID": dev('A'), "introducedBy": dev('C')}, {"deviceID": dev('B')}
    ]});
    let mut actual = json!({"path": "/music", "devices": [
        {"deviceID": dev('B'), "introducedBy": "", "encryptionPassword": ""},
        {"deviceID": dev('A'), "introducedBy": dev('C'), "encryptionPassword": ""}
    ]});
    assert!(folder_matches(&actual, &wanted));
    actual["devices"][1]["introducedBy"] = json!(dev('D'));
    assert!(!folder_matches(&actual, &wanted));
}
