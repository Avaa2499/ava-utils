//! One harmless end-to-end command per wired crate, in a fresh `AU_HOME`.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_ava-utils");

/// Held while a fake tool script is written and while any program is started, so no fork
/// can hold a script's write handle when it is executed (Linux ETXTBSY).
static SCRIPT_ACCESS: Mutex<()> = Mutex::new(());

/// A fresh install folder; on drop the crate process is killed by its `run/pid`.
struct Home {
    dir: PathBuf,
    krate: &'static str,
}

impl Home {
    fn new(krate: &'static str, config: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("au-wired-{krate}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.toml"), config).unwrap();
        Home { dir, krate }
    }

    /// Answer yes, run the command, and return the reply JSON.
    fn ok(&self, args: &[&str]) -> Value {
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        let mut child = Command::new(BIN)
            .args(args)
            .env("AU_HOME", &self.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"y\n").unwrap();
        let output = child.wait_with_output().unwrap();
        let out = String::from_utf8_lossy(&output.stdout).into_owned();
        let err = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "{out} {err}");
        let json = out.split_once("Run? [y/N] ").expect("prompt").1;
        serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}: {json}"))
    }
}

/// Write an executable fake tool script.
fn write_script(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

impl Drop for Home {
    fn drop(&mut self) {
        let pid = fs::read_to_string(self.dir.join(self.krate).join("run/pid"));
        if let Ok(pid) = pid {
            let _ = Command::new("kill").arg(pid.trim()).status();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn calendar_between_and_add() {
    let home = Home::new("calendar", "[calendar]\nfile = \"cal.ics\"\n");
    let added = home.ok(&[
        "calendar",
        "add",
        "lunch",
        "2026-12-03T12:00:00Z",
        "--place",
        "home",
    ]);
    assert_eq!(added["Added"]["title"], "lunch");
    let found = home.ok(&[
        "calendar",
        "between",
        "2026-12-03T00:00:00Z",
        "2026-12-04T00:00:00Z",
    ]);
    assert_eq!(found["Events"]["events"][0]["place"], "home");
    assert!(home.dir.join("calendar/cal.ics").exists());
}

#[test]
fn contacts_add_and_find() {
    let home = Home::new("contacts", "[contacts]\nfile = \"book.vcf\"\n");
    let added = home.ok(&["contacts", "add", "Ann Lee", "--email", "ann@example.org"]);
    assert_eq!(added["outcome"]["Added"]["name"], "Ann Lee");
    let found = home.ok(&["contacts", "find", "ann"]);
    assert_eq!(found["outcome"]["Found"][0]["emails"][0], "ann@example.org");
    assert!(home.dir.join("contacts/book.vcf").exists());
}

#[test]
fn todo_list_add_and_all() {
    let home = Home::new("todo-list", "[todo-list]\nfile = \"tasks.ics\"\n");
    let added = home.ok(&["todo-list", "add", "milk", "2026-12-03T09:00:00Z"]);
    assert_eq!(added["Added"]["task"]["due_ms"], 1_796_288_400_000_i64);
    let all = home.ok(&["todo-list", "all"]);
    assert_eq!(all["Tasks"]["tasks"][0]["title"], "milk");
    assert!(home.dir.join("todo-list/tasks.ics").exists());
}

#[test]
fn file_finder_find() {
    let home = Home::new("file-finder", "");
    let tree = home.dir.join("tree");
    fs::create_dir_all(&tree).unwrap();
    fs::write(tree.join("a.txt"), "hello").unwrap();
    fs::write(tree.join("b.log"), "").unwrap();
    let found = home.ok(&[
        "file-finder",
        "find",
        tree.to_str().unwrap(),
        "name",
        "*.txt",
    ]);
    let paths = found["paths"].as_array().unwrap();
    assert_eq!(paths.len(), 1, "{found}");
    assert!(paths[0].as_str().unwrap().ends_with("a.txt"));
}

#[test]
fn disk_usage_measure() {
    let home = Home::new("disk-usage", "");
    let tree = home.dir.join("tree");
    fs::create_dir_all(tree.join("big")).unwrap();
    fs::write(tree.join("big/f"), vec![0u8; 100_000]).unwrap();
    let measured = home.ok(&["disk-usage", "measure", tree.to_str().unwrap()]);
    let folders = measured["folders"].as_array().unwrap();
    assert!(!folders.is_empty(), "{measured}");
    assert!(folders[0]["bytes"].as_u64().unwrap() >= 100_000);
    assert!(measured["drives"].is_array());
}

#[test]
fn trash_lister_list() {
    let home = Home::new("trash-lister", "");
    let trash = home.dir.join("trash");
    fs::create_dir_all(trash.join("files")).unwrap();
    fs::create_dir_all(trash.join("info")).unwrap();
    fs::write(trash.join("files/old.txt"), "x").unwrap();
    fs::write(
        trash.join("info/old.txt.trashinfo"),
        "[Trash Info]\nPath=/home/someone/old.txt\nDeletionDate=2026-12-03T09:00:00\n",
    )
    .unwrap();
    fs::write(
        home.dir.join("config.toml"),
        format!(
            "[trash-lister]\nhome_trash = \"{}\"\ndrives = \"\"\ntimezone = \"UTC\"\n",
            trash.display()
        ),
    )
    .unwrap();
    let listed = home.ok(&["trash-lister", "list"]);
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{listed}");
    assert_eq!(items[0]["original_path"], "/home/someone/old.txt");
    assert_eq!(items[0]["deleted_ms"], 1_796_288_400_000_i64);
}

#[test]
fn recent_files_list() {
    let home = Home::new("recent-files", "");
    let xbel = home.dir.join("recent.xbel");
    fs::write(
        &xbel,
        r#"<?xml version="1.0"?><xbel version="1.0" xmlns:b="http://www.freedesktop.org/standards/desktop-bookmarks"><bookmark href="file:///home/someone/a.txt" added="2026-12-03T09:00:00Z" modified="2026-12-03T09:00:00Z" visited="2026-12-03T09:00:00Z"><info><metadata owner="http://freedesktop.org"><b:applications><b:application name="editor" modified="2026-12-03T09:00:00Z" exec="editor %u" count="1"/></b:applications></metadata></info></bookmark></xbel>"#,
    )
    .unwrap();
    fs::write(
        home.dir.join("config.toml"),
        format!("[recent-files]\nfile = \"{}\"\n", xbel.display()),
    )
    .unwrap();
    let listed = home.ok(&["recent-files", "list"]);
    let files = listed["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{listed}");
    assert_eq!(files[0]["uri"], "file:///home/someone/a.txt");
    assert_eq!(files[0]["app"], "editor");
}

#[test]
fn git_reader_commits_and_summary() {
    let home = Home::new("git-reader", "");
    let repo = home.dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    fs::write(repo.join("a.txt"), "hello").unwrap();
    git(&["add", "a.txt"]);
    git(&[
        "-c",
        "user.name=T",
        "-c",
        "user.email=t@example.org",
        "commit",
        "-q",
        "-m",
        "first",
    ]);
    let repo = repo.to_str().unwrap();
    let commits = home.ok(&["git-reader", "commits", repo, "--files"]);
    let list = commits["result"]["Commits"].as_array().unwrap();
    assert_eq!(list.len(), 1, "{commits}");
    assert_eq!(list[0]["message"], "first\n");
    assert_eq!(list[0]["files"][0], "a.txt");
    let summary = home.ok(&["git-reader", "summary", repo]);
    assert_eq!(summary["result"]["Summary"]["total"], 1);
    assert_eq!(summary["result"]["Summary"]["by_file"][0]["path"], "a.txt");
}

#[test]
fn system_sensor_read() {
    let home = Home::new("system-sensor", "[system-sensor]\ncpu_window_ms = \"10\"\n");
    let reading = home.ok(&["system-sensor", "read"]);
    assert!(
        reading["memory"]["total_bytes"].as_u64().unwrap() > 0,
        "{reading}"
    );
    assert!(reading["cpu_core_use_percent"].is_object());
}

#[test]
fn process_lister_list() {
    let home = Home::new("process-lister", "");
    let listed = home.ok(&["process-lister", "list"]);
    let me = std::process::id();
    assert!(
        listed["processes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["pid"] == me),
        "{listed}"
    );
}

#[test]
fn package_lister_list() {
    let home = Home::new("package-lister", "");
    let nowhere = home.dir.join("none");
    let config = format!(
        "[package-lister]\nrpm_db = \"{0}/rpm.sqlite\"\nflatpak_system_dir = \"{0}/fp-system\"\nflatpak_user_dir = \"{0}/fp-user\"\n",
        nowhere.display()
    );
    fs::write(home.dir.join("config.toml"), config).unwrap();
    let listed = home.ok(&["package-lister", "list"]);
    assert!(listed["rpms"].as_array().unwrap().is_empty(), "{listed}");
    assert!(listed["flatpaks"].is_array());
    assert!(!home.dir.join("none/rpm.sqlite").exists());
}

#[test]
fn log_reader_read() {
    let home = Home::new("log-reader", "");
    let logs = home.dir.join("var-log");
    fs::create_dir_all(&logs).unwrap();
    fs::write(
        logs.join("syslog"),
        "<34>1 2026-01-01T00:00:00Z host sshd 42 id - first\n",
    )
    .unwrap();
    write_script(&home.dir.join("dmesg"), "#!/bin/sh\n");
    let config = format!(
        "[log-reader]\nlog_dir = \"{0}/var-log\"\ndmesg_path = \"{0}/dmesg\"\njournalctl_path = \"{0}/no-journalctl\"\n",
        home.dir.display()
    );
    fs::write(home.dir.join("config.toml"), config).unwrap();
    let read = home.ok(&["log-reader", "read", "--program", "sshd", "--priority", "2"]);
    let lines = read["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 1, "{read}");
    assert_eq!(lines[0]["message"], "first");
    assert_eq!(lines[0]["time_ms"], 1_767_225_600_000_i64);
}

#[test]
fn firmware_lister_list() {
    let home = Home::new("firmware-lister", "");
    let client = home.dir.join("fwupdmgr");
    write_script(
        &client,
        r#"#!/bin/sh
case "$3" in
get-devices) printf '%s' '{"Devices":[{"DeviceId":"bios","Name":"BIOS","Version":"1.0","Flags":["updatable"]}]}' ;;
get-updates) printf '%s' '{"Devices":[{"DeviceId":"bios","Releases":[{"Version":"2.0"}]}]}' ;;
*) exit 99 ;;
esac
"#,
    );
    let config = format!(
        "[firmware-lister]\nfwupdmgr_path = \"{}\"\n",
        client.display()
    );
    fs::write(home.dir.join("config.toml"), config).unwrap();
    let listed = home.ok(&["firmware-lister", "list"]);
    let device = &listed["devices"][0];
    assert_eq!(device["id"], "bios", "{listed}");
    assert_eq!(device["version"], "1.0");
    assert_eq!(device["update_versions"][0], "2.0");
}

#[test]
fn drive_health_reader_read() {
    let home = Home::new("drive-health-reader", "");
    let busctl = home.dir.join("busctl");
    write_script(
        &busctl,
        "#!/bin/sh\necho '{\"type\":\"a{oa{sa{sv}}}\",\"data\":[{}]}'\n",
    );
    let config = format!(
        "[drive-health-reader]\nbusctl_path = \"{}\"\n",
        busctl.display()
    );
    fs::write(home.dir.join("config.toml"), config).unwrap();
    let read = home.ok(&["drive-health-reader", "read"]);
    assert!(read["drives"].as_array().unwrap().is_empty(), "{read}");
    assert_eq!(read["stopped"], false);
}

#[test]
fn clipboard_set_and_read() {
    let home = Home::new("clipboard", "");
    write_script(
        &home.dir.join("wl-copy"),
        "#!/bin/sh\ncd -- \"$(dirname -- \"$0\")\"\ncat > selection\n",
    );
    write_script(
        &home.dir.join("wl-paste"),
        r#"#!/bin/sh
cd -- "$(dirname -- "$0")"
case "$*" in
'--list-types') printf 'text/plain;charset=utf-8\n' ;;
'--no-newline --type text/plain;charset=utf-8') cat selection ;;
*) exit 27 ;;
esac
"#,
    );
    let config = format!(
        "[clipboard]\nbackend = \"wayland\"\nwl_copy = \"{0}/wl-copy\"\nwl_paste = \"{0}/wl-paste\"\nxclip = \"{0}/no-xclip\"\n",
        home.dir.display()
    );
    fs::write(home.dir.join("config.toml"), config).unwrap();
    let set = home.ok(&["clipboard", "set", "text", "hello"]);
    assert_eq!(set, "Set");
    assert_eq!(fs::read(home.dir.join("selection")).unwrap(), b"hello");
    let read = home.ok(&["clipboard", "read"]);
    assert_eq!(read["Read"]["Text"], "hello", "{read}");
}

#[test]
fn downloader_get_from_local_server() {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    let home = Home::new("downloader", "");
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}/file.txt", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nabcdef")
            .unwrap();
    });
    let got = home.ok(&["downloader", "get", &url]);
    server.join().unwrap();
    let path = PathBuf::from(got["path"].as_str().unwrap());
    assert!(path.starts_with(home.dir.join("downloader")), "{got}");
    assert_eq!(fs::read(&path).unwrap(), b"abcdef");
}

/// A local HTTP server that answers its first request with `body` as JSON; returns its base URL.
fn serve_json(body: &'static str) -> (String, std::thread::JoinHandle<()>) {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(reply.as_bytes()).unwrap();
    });
    (url, server)
}

#[test]
fn weather_fetcher_forecast_from_local_server() {
    let (url, server) = serve_json(
        r#"{"hourly":{"time":[1796306400,1796310000],"temperature_2m":[9.25,null],"rain":[0.4,null],"precipitation_probability":[80,null],"weather_code":[61,null]}}"#,
    );
    let home = Home::new(
        "weather-fetcher",
        &format!(
            "[weather-fetcher]\nforecast_url = \"{url}\"\ngeocoding_url = \"http://127.0.0.1:1/\"\n"
        ),
    );
    let forecast = home.ok(&["weather-fetcher", "forecast", "51.5,-0.12", "1"]);
    server.join().unwrap();
    assert_eq!(forecast["latitude"], 51.5, "{forecast}");
    assert_eq!(forecast["hourly"].as_array().unwrap().len(), 2);
    assert_eq!(forecast["hourly"][0]["temperature_c"], 9.25);
    assert!(forecast["hourly"][1]["temperature_c"].is_null());
}

#[test]
fn web_searcher_search_from_local_server() {
    let (url, server) = serve_json(
        r#"{"results":[{"title":"Example","url":"https://example.org/","content":"A snippet"}]}"#,
    );
    let home = Home::new(
        "web-searcher",
        &format!("[web-searcher]\nsearch_url = \"{url}search\"\n"),
    );
    let found = home.ok(&["web-searcher", "search", "example", "domain"]);
    server.join().unwrap();
    assert_eq!(found["results"][0]["title"], "Example", "{found}");
    assert_eq!(found["results"][0]["link"], "https://example.org/");
    assert_eq!(found["results"][0]["snippet"], "A snippet");
}

#[test]
fn network_sensor_speed_from_local_server() {
    let (url, server) = serve_json("0123456789");
    let home = Home::new(
        "network-sensor",
        &format!("[network-sensor]\nspeed_url = \"{url}\"\n"),
    );
    let speed = home.ok(&["network-sensor", "speed"]);
    server.join().unwrap();
    assert_eq!(speed["Speed"]["bytes"], 10, "{speed}");
    assert!(speed["Speed"]["bits_per_second"].as_u64().unwrap() > 0);
}
