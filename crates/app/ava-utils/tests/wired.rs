//! One harmless end-to-end command per wired crate, in a fresh `AU_HOME`.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use serde_json::Value;

mod common;

#[path = "../../../system/bluetooth/src/fake_bluez.rs"]
mod fake_bluez;
#[path = "../../../media/player/src/fake_mpv_build.rs"]
mod fake_mpv_build;

const BIN: &str = env!("CARGO_BIN_EXE_ava-utils");

/// Held while a fake tool script is written and while any program is started, so no fork
/// can hold a script's write handle when it is executed (Linux ETXTBSY).
static SCRIPT_ACCESS: Mutex<()> = Mutex::new(());

/// A fresh install folder with its own crate process.
struct Home {
    dir: PathBuf,
    krate: &'static str,
}

impl Home {
    fn new(krate: &'static str, config: &str) -> Self {
        let home = Home {
            dir: common::fresh_home(&format!("au-wired-{krate}")),
            krate,
        };
        fs::write(home.dir.join("config.toml"), config).unwrap();
        home
    }

    /// Run the command and return the reply JSON.
    fn ok(&self, args: &[&str]) -> Value {
        self.ok_with_input(args, b"")
    }

    fn ok_with_input(&self, args: &[&str], input: &[u8]) -> Value {
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        let mut child = Command::new(BIN)
            .args(args)
            .env("AU_HOME", &self.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let written = child.stdin.take().unwrap().write_all(input);
        let output = child.wait_with_output().unwrap();
        written.unwrap();
        let out = String::from_utf8_lossy(&output.stdout).into_owned();
        let err = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "{out} {err}");
        let json = if args.starts_with(&["playback-log", "delete"]) {
            out.split_once("Run? [y/N] ").expect("prompt").1
        } else {
            &out
        };
        serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}: {json}"))
    }
}

/// A running over-time command: the visitor process and the lines it prints.
struct Stream {
    child: Child,
    lines: Receiver<String>,
}

impl Home {
    /// Start the visitor and leave it running.
    fn stream(&self, args: &[&str]) -> Stream {
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        let mut child = Command::new(BIN)
            .args(args)
            .env("AU_HOME", &self.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    return;
                }
            }
        });
        Stream { child, lines }
    }

    /// Kill the visitor (as Ctrl-C would), then check the crate still runs and logged that
    /// nobody was waiting.
    fn visitor_goes_away(&self, mut stream: Stream) {
        stream.child.kill().unwrap();
        stream.child.wait().unwrap();
        let pid = fs::read_to_string(self.dir.join(self.krate).join("run/pid")).unwrap();
        let log = self
            .dir
            .join(self.krate)
            .join("logs")
            .join(format!("{}.log", self.krate));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let text = fs::read_to_string(&log).unwrap_or_default();
            if text.contains("nobody was waiting") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "no nobody-waiting line in {text}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            std::path::Path::new("/proc").join(pid.trim()).exists(),
            "the crate died with its visitor"
        );
    }
}

impl Stream {
    /// The next result line (its JSON), within `within`. `between` runs while waiting.
    fn next_result(&self, within: Duration, mut between: impl FnMut()) -> Value {
        let deadline = Instant::now() + within;
        loop {
            between();
            let left = deadline.saturating_duration_since(Instant::now());
            match self
                .lines
                .recv_timeout(left.min(Duration::from_millis(300)))
            {
                Ok(line) => {
                    if line.starts_with("{\"job_id\"") {
                        return serde_json::from_str(&line)
                            .unwrap_or_else(|e| panic!("{e}: {line}"));
                    }
                }
                Err(RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
                Err(_) => panic!("no result line within {within:?}"),
            }
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // Stop the visitor before Home can scan for servers. It could otherwise restart one.
        if let Err(error) = self.child.kill().and_then(|()| self.child.wait())
            && !self.child.try_wait().is_ok_and(|status| status.is_some())
        {
            eprintln!("stop streaming visitor {}: {error}", self.child.id());
        }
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
        common::clean_home(&self.dir, self.krate);
    }
}

#[test]
fn bluetooth_lists_devices_and_streams_connection_changes() {
    let home = Home::new("bluetooth", "");
    let fake = fake_bluez::Bluez::new(&home.dir, &SCRIPT_ACCESS);
    fs::write(
        home.dir.join("config.toml"),
        format!("[bluetooth]\nbus_address = {:?}\n", fake.bus.address),
    )
    .unwrap();

    let listed = home.ok(&["bluetooth", "list"]);
    let headset = &listed["Listed"]["devices"][0];
    assert_eq!(headset["name"], "Headset");
    assert_eq!(headset["battery_percent"], 73);
    assert_eq!(headset["connected"], true);
    assert_eq!(fake.reads.load(Ordering::Relaxed), 1);

    let stream = home.stream(&["bluetooth", "watch"]);
    let log = home.dir.join("bluetooth/logs/bluetooth.log");
    let mut sent = false;
    let message = stream.next_result(Duration::from_secs(10), || {
        if !sent
            && fs::read_to_string(&log)
                .is_ok_and(|text| text.contains("Watching BlueZ connection changes"))
        {
            fake.connected.store(false, Ordering::Relaxed);
            fake.service
                .emit_signal(
                    None::<&str>,
                    fake_bluez::DEVICE_PATH,
                    "org.freedesktop.DBus.Properties",
                    "PropertiesChanged",
                    &(
                        "org.bluez.Device1",
                        std::collections::HashMap::from([(
                            "Connected",
                            zbus::zvariant::OwnedValue::from(false),
                        )]),
                        Vec::<String>::new(),
                    ),
                )
                .unwrap();
            sent = true;
        }
    });
    home.visitor_goes_away(stream);
    let device = &message["result"]["ConnectionChanged"];
    assert_eq!(device["name"], "Headset");
    assert_eq!(device["connected"], false);
    assert_eq!(device["battery_percent"], 73);
    assert_eq!(fake.reads.load(Ordering::Relaxed), 2);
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
    let listed = home.ok(&["contacts", "list"]);
    assert_eq!(listed, found);
    assert_eq!(listed, home.ok(&["contacts", "find", ""]));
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
fn reply_over_a_small_size_limit_comes_complete() {
    let home = Home::new("file-finder", "size_limit = 1024\n");
    let tree = home.dir.join("tree");
    fs::create_dir_all(&tree).unwrap();
    for n in 0..200 {
        fs::write(tree.join(format!("file-number-{n:04}.txt")), "").unwrap();
    }
    let found = home.ok(&[
        "file-finder",
        "find",
        tree.to_str().unwrap(),
        "name",
        "*.txt",
    ]);
    let paths = found["paths"].as_array().unwrap();
    assert_eq!(paths.len(), 200, "{found}");
    assert!(found.to_string().len() > 1024 * 4);
}

#[test]
fn reply_over_a_tiny_disk_size_goes_through_a_file() {
    let home = Home::new("file-finder", "size_limit = 1024\ndisk_size = 2048\n");
    let tree = home.dir.join("tree");
    fs::create_dir_all(&tree).unwrap();
    for n in 0..200 {
        fs::write(tree.join(format!("file-number-{n:04}.txt")), "").unwrap();
    }
    let found = home.ok(&[
        "file-finder",
        "find",
        tree.to_str().unwrap(),
        "name",
        "*.txt",
    ]);
    assert_eq!(found["paths"].as_array().unwrap().len(), 200, "{found}");
    let crate_dir = home.dir.join("file-finder");
    let start = Instant::now();
    while fs::read_dir(&crate_dir)
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().contains(".tmp-"))
    {
        assert!(start.elapsed() < Duration::from_secs(5), "temp file stayed");
        std::thread::sleep(Duration::from_millis(20));
    }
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
        "#!/bin/sh\ncd -- \"$(dirname -- \"$0\")\"\nprintf '%s\\n' \"$*\" > selection-type\ncat > selection\n",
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
    let image = home.dir.join("picture.data");
    let bytes = b"P6\n1 1\n255\n\xff\x00\x00";
    fs::write(&image, bytes).unwrap();
    assert_eq!(
        home.ok(&["clipboard", "set", "image", image.to_str().unwrap()]),
        "Set"
    );
    assert_eq!(fs::read(home.dir.join("selection")).unwrap(), bytes);
    assert_eq!(
        fs::read_to_string(home.dir.join("selection-type")).unwrap(),
        "--type image/x-portable-anymap\n"
    );
}

#[test]
fn audio_control_state_and_volume_with_fake_tools() {
    let home = Home::new("audio-control", "");
    write_script(
        &home.dir.join("pw-dump"),
        "#!/bin/sh\ncd -- \"$(dirname -- \"$0\")\"\ncat dump.json\n",
    );
    write_script(
        &home.dir.join("wpctl"),
        r#"#!/bin/sh
cd -- "$(dirname -- "$0")"
case "$1" in
get-volume) echo 'Volume: 0.25 [MUTED]' ;;
set-volume) echo "$3" > volume-set ;;
set-mute) echo "$2 $3" > mute-set ;;
*) exit 27 ;;
esac
"#,
    );
    fs::write(
        home.dir.join("dump.json"),
        r#"[
{"id":7,"type":"PipeWire:Interface:Node","info":{"props":{"media.class":"Audio/Sink","node.name":"fake.sink","node.description":"Fake Speakers"}}},
{"id":8,"type":"PipeWire:Interface:Metadata","props":{"metadata.name":"default"},"metadata":[{"key":"default.audio.sink","value":{"name":"fake.sink"}}]}
]"#,
    )
    .unwrap();
    let config = format!(
        "[audio-control]\nallow_volume_boost = true\nwpctl = \"{0}/wpctl\"\npw_dump = \"{0}/pw-dump\"\n",
        home.dir.display()
    );
    fs::write(home.dir.join("config.toml"), config).unwrap();
    let state = home.ok(&["audio-control", "state"]);
    let output = &state["State"]["output"];
    assert_eq!(output["device"]["name"], "fake.sink", "{state}");
    assert_eq!(output["volume_percent"], 25, "{state}");
    assert_eq!(output["muted"], true, "{state}");
    assert!(state["State"]["input"].is_null(), "{state}");
    let set = home.ok(&["audio-control", "volume", "150"]);
    assert_eq!(set["Volume"]["percent"], 150, "{set}");
    assert_eq!(
        fs::read_to_string(home.dir.join("volume-set")).unwrap(),
        "150%\n"
    );
    for (command, target, reply) in [
        ("mute", "@DEFAULT_AUDIO_SINK@", "Mute"),
        ("mic-mute", "@DEFAULT_AUDIO_SOURCE@", "MicMute"),
    ] {
        for (state, muted) in [("on", true), ("off", false)] {
            let result = home.ok(&["audio-control", command, state]);
            assert_eq!(result[reply]["muted"], muted);
            assert_eq!(
                fs::read_to_string(home.dir.join("mute-set")).unwrap(),
                format!("{target} {}\n", u8::from(muted))
            );
        }
    }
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
fn serve_json(body: impl Into<String>) -> (String, std::thread::JoinHandle<()>) {
    use std::io::Read;
    use std::net::TcpListener;
    let body = body.into();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse().unwrap();
            }
        }
        reader.read_exact(&mut vec![0; length]).unwrap();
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

#[test]
fn file_watcher_reports_a_new_file_then_survives_its_visitor() {
    let watched = std::env::temp_dir().join(format!("au-wired-watched-{}", std::process::id()));
    let _ = fs::remove_dir_all(&watched);
    fs::create_dir_all(&watched).unwrap();
    let home = Home::new(
        "file-watcher",
        "[file-watcher]\nquiet_ms = 100\nmax_delay_ms = 500\n",
    );
    let stream = home.stream(&["file-watcher", "watch", watched.to_str().unwrap()]);
    let mut count = 0;
    let result = stream.next_result(Duration::from_secs(10), || {
        count += 1;
        fs::write(watched.join(format!("touched-{count}")), "x").unwrap();
    });
    assert!(result["job_id"].as_str().unwrap().len() == 32, "{result}");
    assert!(
        result["result"].to_string().contains("touched-"),
        "{result}"
    );
    home.visitor_goes_away(stream);
    let _ = fs::remove_dir_all(&watched);
}

#[test]
fn clock_listen_emits_a_tick_then_survives_its_visitor() {
    let home = Home::new("clock", "[clock]\ntime_zone = \"UTC\"\n");
    let added = home.ok(&["clock", "add", "every", "1", "minutes", "--missed", "once"]);
    assert_eq!(added["result"]["Added"]["id"], 1, "{added}");
    // Move the schedule's cursor back so its due time has already passed.
    let state_path = home.dir.join("clock/jobs/state.json");
    let mut state: Value = serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
    for entry in state["schedules"].as_object_mut().unwrap().values_mut() {
        let cursor = entry["cursor_ms"].as_i64().unwrap();
        entry["cursor_ms"] = Value::from(cursor - 180_000);
    }
    fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();
    let stream = home.stream(&["clock", "listen"]);
    let tick = stream.next_result(Duration::from_secs(10), || {});
    assert_eq!(tick["result"]["result"]["Tick"]["id"], 1, "{tick}");
    home.visitor_goes_away(stream);
}

#[test]
fn usb_watcher_reports_an_event_then_survives_its_visitor() {
    let home = Home::new("usb-watcher", "");
    let tools = home.dir.join("tools");
    fs::create_dir_all(tools.join("sys")).unwrap();
    fs::write(tools.join("mountinfo"), "").unwrap();
    write_script(
        &tools.join("udevadm"),
        "#!/bin/sh\nprintf 'UDEV  [1.0] add /devices/pci0000:00/usb1/1-1 (usb)\\nACTION=add\\nSUBSYSTEM=usb\\nDEVTYPE=usb_device\\nDEVPATH=/devices/pci0000:00/usb1/1-1\\nID_MODEL=Fake Stick\\n\\n'\nexec sleep 600\n",
    );
    fs::write(
        home.dir.join("config.toml"),
        format!(
            "[usb-watcher]\nudevadm_path = \"{0}/udevadm\"\nsysfs_root = \"{0}/sys\"\nmountinfo_path = \"{0}/mountinfo\"\n",
            tools.display()
        ),
    )
    .unwrap();
    let stream = home.stream(&["usb-watcher", "watch"]);
    let event = stream.next_result(Duration::from_secs(10), || {});
    assert_eq!(event["result"]["Event"]["name"], "Fake Stick", "{event}");
    assert_eq!(event["result"]["Event"]["action"], "PluggedIn", "{event}");
    home.visitor_goes_away(stream);
}

#[test]
fn network_sensor_watch_emits_state_then_survives_its_visitor() {
    let home = Home::new("network-sensor", "");
    let tools = home.dir.join("tools");
    fs::create_dir_all(tools.join("net/eth0")).unwrap();
    fs::write(tools.join("net/eth0/speed"), "1000\n").unwrap();
    write_script(
        &tools.join("nmcli"),
        "#!/bin/sh\ncase \"$*\" in\n*monitor*) exec sleep 600;;\n*connectivity*) echo full;;\n*status*) echo 'eth0:ethernet:connected';;\nesac\n",
    );
    fs::write(
        home.dir.join("config.toml"),
        format!(
            "[network-sensor]\nnmcli_path = \"{0}/nmcli\"\nsys_net_path = \"{0}/net\"\n",
            tools.display()
        ),
    )
    .unwrap();
    let stream = home.stream(&["network-sensor", "watch"]);
    let state = stream.next_result(Duration::from_secs(10), || {});
    assert_eq!(state["result"]["State"]["online"], true, "{state}");
    assert_eq!(
        state["result"]["State"]["links"][0]["interface"], "eth0",
        "{state}"
    );
    home.visitor_goes_away(stream);
}

/// One request the fake Syncthing saw: request line, X-API-Key header, body.
type Seen = (String, String, String);

/// A local fake Syncthing API: answers exactly `count` requests, then returns what it saw as
/// (request line, X-API-Key header, body).
fn fake_syncthing(
    count: usize,
    local: &'static str,
    peer: &'static str,
) -> (String, std::thread::JoinHandle<Vec<Seen>>) {
    use serde_json::json;
    use std::io::Read;
    use std::net::TcpListener;
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for _ in 0..count {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let (mut length, mut key) = (0, String::new());
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                let (name, value) = line.split_once(':').unwrap();
                match name.to_ascii_lowercase().as_str() {
                    "content-length" => length = value.trim().parse().unwrap(),
                    "x-api-key" => key = value.trim().to_string(),
                    _ => {}
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let request = request.trim().to_string();
            let mut parts = request.split_whitespace();
            let (status, reply) = match (parts.next().unwrap(), parts.next().unwrap()) {
                ("GET", "/rest/config/folders") => ("200 OK", "[]".into()),
                ("GET", "/rest/config/devices") => (
                    "200 OK",
                    json!([{"deviceID": local, "name": "local"}, {"deviceID": peer, "name": "phone"}])
                        .to_string(),
                ),
                ("GET", "/rest/config/defaults/folder") => (
                    "200 OK",
                    json!({
                        "type": "sendreceive",
                        "devices": [{"deviceID": local, "introducedBy": "", "encryptionPassword": ""}],
                    })
                    .to_string(),
                ),
                ("GET", path) if path.strip_prefix("/rest/svc/deviceid?id=") == Some(peer) => {
                    ("200 OK", json!({"id": peer}).to_string())
                }
                ("POST", "/rest/config/folders") => ("200 OK", String::new()),
                _ => ("404 Not Found", String::new()),
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
            stream.write_all(reply.as_bytes()).unwrap();
            seen.push((request, key, String::from_utf8(body).unwrap()));
        }
        seen
    });
    (url, server)
}

#[test]
fn syncer_add_folder_against_a_fake_syncthing() {
    let local = "AAAAAAA-AAAAAAA-AAAAAAA-AAAAAAA-AAAAAAA-AAAAAAA-AAAAAAA-AAAAAQQ";
    let device = "P56IOI7-MZJNU2Y-IQGDREY-DM2MGTI-MGL3BXN-PQ6W5BM-TBBZ4TJ-XZWICQ2";
    let (url, server) = fake_syncthing(5, local, device);
    let home = Home::new("syncer", "");
    fs::write(home.dir.join("key"), "wired-test-key\n").unwrap();
    let config = format!(
        "[syncer]\napi_url = \"{url}\"\napi_key_command = \"cat {}/key\"\n",
        home.dir.display()
    );
    fs::write(home.dir.join("config.toml"), config).unwrap();
    let added = home.ok(&[
        "syncer",
        "add-folder",
        "docs",
        "/srv/docs",
        "--label",
        "Docs",
        "--device",
        device,
    ]);
    let seen = server.join().unwrap();
    assert_eq!(added["FolderAdded"]["id"], "docs", "{added}");
    assert!(seen.iter().all(|(_, key, _)| key == "wired-test-key"));
    assert_eq!(
        seen[3].0,
        format!("GET /rest/svc/deviceid?id={device} HTTP/1.1")
    );
    let (request, _, body) = seen.last().unwrap();
    assert_eq!(request, "POST /rest/config/folders HTTP/1.1");
    let body: Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["id"], "docs");
    assert_eq!(body["label"], "Docs");
    assert_eq!(body["path"], "/srv/docs");
    assert_eq!(
        body["devices"],
        serde_json::json!([
            {"deviceID": local, "introducedBy": "", "encryptionPassword": ""},
            {"deviceID": device}
        ])
    );
    assert!(home.dir.join("syncer/jobs").is_dir());
    let log = fs::read_to_string(home.dir.join("syncer/logs/syncer.log")).unwrap_or_default();
    assert!(!log.contains("wired-test-key"));
}

#[test]
fn hasher_hash_and_verify_a_local_file() {
    let home = Home::new("hasher", "[hasher]\nalgorithm = \"sha256\"\n");
    let file = home.dir.join("input");
    fs::write(&file, b"abc").unwrap();
    let file = file.to_str().unwrap();
    let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    let hash = home.ok(&["hasher", "hash", file]);
    assert_eq!(hash["Hash"]["algorithm"], "sha256");
    assert_eq!(hash["Hash"]["digest"], digest);
    let verified = home.ok(&["hasher", "verify", file, digest]);
    assert_eq!(verified["Verified"]["matches"], true);
    assert_eq!(fs::read(file).unwrap(), b"abc");
}

#[test]
fn metadata_probe_reports_only_header_problems() {
    let home = Home::new("metadata-probe", "");
    let tool = home.dir.join("exiftool");
    write_script(
        &tool,
        r#"#!/bin/sh
test "$3" = "-fast" || exit 99
printf '%s\n' '[{"File:FileType":"JPEG","File:FileTypeExtension":"JPG","File:MIMEType":"image/jpeg","File:ImageWidth":640,"IFD0:Model":"Fake Camera"}]'
"#,
    );
    fs::write(
        home.dir.join("config.toml"),
        format!("[metadata-probe]\nexiftool_path = \"{}\"\n", tool.display()),
    )
    .unwrap();
    let photo = home.dir.join("photo.jpg");
    let mislabeled = home.dir.join("photo.mp3");
    let missing = home.dir.join("missing.jpg");
    fs::write(&photo, b"fake JPEG header").unwrap();
    fs::write(&mislabeled, b"fake JPEG header").unwrap();

    let response = home.ok(&[
        "metadata-probe",
        "probe",
        "--only-problems",
        photo.to_str().unwrap(),
        mislabeled.to_str().unwrap(),
        missing.to_str().unwrap(),
    ]);
    let files = response["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{response}");
    assert_eq!(files[0]["path"], mislabeled.to_str().unwrap());
    assert_eq!(files[0]["file_type"], "JPEG");
    assert_eq!(files[0]["tags"]["IFD0:Model"], "Fake Camera");
    assert_eq!(files[0]["extension_mismatch"], true);
    assert_eq!(files[1]["path"], missing.to_str().unwrap());
    assert!(files[1]["unreadable"].is_string());
    assert_eq!(response["stopped"], false);
}

#[test]
fn mail_parser_parse() {
    let home = Home::new("mail-parser", "[mail-parser]\n");
    let path = home.dir.join("message.eml");
    let message = b"From: Ava <ava@example.test>\r\nTo: Reader <reader@example.test>\r\n\
Subject: Sample\r\nContent-Type: text/html\r\n\r\n<p>Hello &amp; goodbye.</p>";
    fs::write(&path, message).unwrap();

    let reply = home.ok(&["mail-parser", "parse", path.to_str().unwrap()]);
    assert_eq!(reply["sender"][0]["address"], "ava@example.test");
    assert_eq!(reply["recipients"][0]["address"], "reader@example.test");
    assert_eq!(reply["subject"], "Sample");
    assert_eq!(reply["body"].as_str().unwrap().trim(), "Hello & goodbye.");
    assert_eq!(fs::read(path).unwrap(), message);
}

#[test]
fn process_watchdog_scores_usage_and_reads_crashes_from_fakes() {
    let home = Home::new("process-watchdog", "");
    let dir = &home.dir;
    let fakes = dir.join("fakes");
    fs::create_dir_all(fakes.join("cores")).unwrap();
    fs::write(fakes.join("stat"), "btime 1000\n").unwrap();
    fs::write(
        fakes.join("kmsg"),
        "6,1,5000000,-;prog[123]: segfault at 0 ip 0 sp 0 error 4 in prog[1+1]\n",
    )
    .unwrap();
    fs::write(fakes.join("cores/core.dumped.0.boot.9.2000000"), "").unwrap();
    fs::create_dir_all(dir.join("clock/run")).unwrap();
    fs::write(dir.join("clock/run/crashes"), "3000000\n").unwrap();
    let config = format!(
        "[process-watchdog]\nkernel_log = \"{0}/kmsg\"\nboot_time_file = \"{0}/stat\"\ncoredump_dir = \"{0}/cores\"\ncrates_dir = \"{1}\"\nsystemctl = \"{0}/no-systemctl\"\n",
        fakes.display(),
        dir.display()
    );
    fs::write(dir.join("config.toml"), config).unwrap();

    let t0: u64 = 10 * 24 * 3_600_000;
    let reading = |cpu: u64| {
        format!(
            r#"{{"processes":[{{"pid":1,"name":"hog","cpu_time_ms":{cpu},"resident_memory_bytes":0,"start_time_ms":{t0},"uid":0,"owner":null}}],"warnings":[]}}"#
        )
    };
    let first = dir.join("first.json");
    let second = dir.join("second.json");
    fs::write(&first, reading(0)).unwrap();
    fs::write(&second, reading(8_640_000)).unwrap();
    let t1 = (t0 + 24 * 3_600_000).to_string();

    let recorded = home.ok(&[
        "process-watchdog",
        "record",
        &t0.to_string(),
        first.to_str().unwrap(),
    ]);
    assert_eq!(recorded["Recorded"]["processes"], 1, "{recorded}");
    home.ok(&["process-watchdog", "record", &t1, second.to_str().unwrap()]);
    let usage = home.ok(&["process-watchdog", "usage", &t1]);
    let hog = &usage["Usage"]["programs"][0];
    assert_eq!(hog["name"], "hog", "{usage}");
    assert_eq!(hog["flagged"], true);
    assert!((hog["cpu_hours"].as_f64().unwrap() - 2.4).abs() < 1e-9);

    let expected = home.ok(&["process-watchdog", "expect", "hog"]);
    assert_eq!(expected["Expected"]["expected"], true);
    let usage = home.ok(&["process-watchdog", "usage", &t1]);
    assert_eq!(usage["Usage"]["programs"][0]["flagged"], false);

    let found = home.ok(&["process-watchdog", "crashes", "0"]);
    let names: Vec<_> = found["Crashes"]["crashes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["program"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["dumped", "prog", "clock"], "{found}");
    assert!(found["Crashes"]["warnings"].as_array().unwrap().is_empty());
}

#[test]
fn text_extractor_extracts_pdf_through_the_registered_command() {
    let home = Home::new("text-extractor", "");
    write_script(
        &home.dir.join("pdftotext"),
        "#!/bin/sh\ntest \"$1 $2 $3 $5\" = \"-layout -enc UTF-8 -\" || exit 77\ntest -f \"$4\" || exit 78\nprintf 'A short document\\f'\n",
    );
    for name in ["pdfimages", "antiword"] {
        write_script(&home.dir.join(name), "#!/bin/sh\nexit 79\n");
    }
    fs::write(
        home.dir.join("config.toml"),
        format!(
            "[text-extractor]\npdftotext_path = \"{0}/pdftotext\"\npdfimages_path = \"{0}/pdfimages\"\nantiword_path = \"{0}/antiword\"\n",
            home.dir.display()
        ),
    )
    .unwrap();
    let document = home.dir.join("input.pdf");
    let input = b"%PDF-1.7";
    fs::write(&document, input).unwrap();

    let reply = home.ok(&[
        "text-extractor",
        "extract",
        document.to_str().unwrap(),
        "120",
    ]);
    assert_eq!(
        reply["Text"],
        serde_json::json!({
            "text": "A short document", "word_count": 3,
            "reading_time_ms": 1500, "warnings": []
        }),
    );
    assert_eq!(fs::read(document).unwrap(), input);
}

#[test]
fn compression_packs_lists_and_unpacks_local_files() {
    let home = Home::new("compression", "[compression]\njob_memory_days = 1\n");
    let file = home.dir.join("input.txt");
    fs::write(&file, b"hello").unwrap();

    let packed = home.ok(&["compression", "pack", "zip", file.to_str().unwrap()]);
    let archive = packed["Packed"]["archive"].as_str().unwrap();
    assert!(PathBuf::from(archive).starts_with(home.dir.join("compression/output")));

    let listed = home.ok(&["compression", "list", archive]);
    assert_eq!(listed["Listed"]["entries"][0]["name"], "input.txt");
    assert_eq!(listed["Listed"]["entries"][0]["size"], 5);

    let unpacked = home.ok(&["compression", "unpack", archive]);
    let folder = PathBuf::from(unpacked["Unpacked"]["folder"].as_str().unwrap());
    assert!(folder.starts_with(home.dir.join("compression/output")));
    assert_eq!(fs::read(folder.join("input.txt")).unwrap(), b"hello");
    assert_eq!(fs::read(file).unwrap(), b"hello");
}

#[test]
fn file_mover_trashes_a_file() {
    let home = Home::new("file-mover", "");
    let trash = home.dir.join("trash");
    fs::write(
        home.dir.join("config.toml"),
        format!(
            "[file-mover]\ntrash_folder = {:?}\njob_memory_days = \"7\"\n",
            trash.to_str().unwrap()
        ),
    )
    .unwrap();
    let input = home.dir.join("input.txt");
    fs::write(&input, b"selected file").unwrap();

    let reply = home.ok(&["file-mover", "trash", input.to_str().unwrap()]);
    let trashed = trash.join("files/input.txt");
    assert_eq!(reply["operations"][0]["action"], "Trash");
    assert_eq!(
        reply["operations"][0]["destination"],
        trashed.to_str().unwrap()
    );
    assert!(reply["skipped"].as_array().unwrap().is_empty());
    assert_eq!(fs::read(trashed).unwrap(), b"selected file");
    assert!(trash.join("info/input.txt.trashinfo").is_file());
    assert!(!input.exists());
}

#[test]
fn file_mover_reports_all_skips_as_a_terminal_failure() {
    let home = Home::new("file-mover", "");
    let input = home.dir.join("input.txt");
    let missing = home.dir.join("missing.txt");
    fs::write(&input, b"selected file").unwrap();
    let args = [
        "file-mover",
        "copy",
        home.dir.to_str().unwrap(),
        input.to_str().unwrap(),
        missing.to_str().unwrap(),
    ];
    let output = Command::new(BIN)
        .args(args)
        .env("AU_HOME", &home.dir)
        .output()
        .unwrap();
    let error = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{error}");
    assert!(output.stdout.is_empty());
    assert!(
        error.contains("file-mover: all files were skipped"),
        "{error}"
    );
    assert!(
        error.contains(&format!(
            "Skipped {}: destination already exists",
            input.display()
        )),
        "{error}"
    );
    assert!(
        error.contains(&format!(
            "Skipped {}: No such file or directory",
            missing.display()
        )),
        "{error}"
    );
}

#[test]
fn bulk_renamer_previews_applies_and_undoes_a_local_rename() {
    let home = Home::new("bulk-renamer", "[bulk-renamer]\njob_memory_days = 1\n");
    let old = home.dir.join("old.txt");
    let new = home.dir.join("1-old.txt");
    fs::write(&old, "keep me").unwrap();
    let old_arg = old.to_str().unwrap();
    let preview = home.ok(&[
        "bulk-renamer",
        "preview",
        "--pattern",
        "{n}-{name}",
        old_arg,
    ]);
    assert_eq!(preview["changes"][0]["from"], old_arg);
    assert_eq!(preview["changes"][0]["to"], new.to_str().unwrap());
    assert!(old.exists());
    assert!(!new.exists());

    let applied = home.ok(&["bulk-renamer", "apply", old_arg, "1-old.txt"]);
    assert_eq!(applied["changes"], preview["changes"]);
    assert!(!old.exists());
    assert_eq!(fs::read_to_string(&new).unwrap(), "keep me");

    let batch = applied["batch_id"].as_str().unwrap();
    let undone = home.ok(&["bulk-renamer", "undo", batch]);
    assert_eq!(undone["batch_id"], batch);
    assert_eq!(fs::read_to_string(old).unwrap(), "keep me");
    assert!(!new.exists());
}

#[test]
fn update_checker_check_with_fake_tools() {
    let home = Home::new("update-checker", "");
    write_script(
        &home.dir.join("dnf"),
        r#"#!/bin/sh
case "$3" in
repoquery) printf '%s\n' 'editor x86_64 2-1' ;;
advisory) printf '%s\n' '[{"nevra":"editor-0:2-1.x86_64"}]' ;;
*) exit 99 ;;
esac
"#,
    );
    write_script(
        &home.dir.join("flatpak"),
        r#"#!/bin/sh
test "$1" = remote-ls && test "$3" = --updates || exit 99
case "$2" in
--user) printf 'app/org.example.Editor/x86_64/stable\t123456789abc\n' ;;
--system) exit 0 ;;
*) exit 99 ;;
esac
"#,
    );
    fs::write(
        home.dir.join("config.toml"),
        format!(
            "[update-checker]\ndnf_path = \"{0}/dnf\"\nflatpak_path = \"{0}/flatpak\"\n",
            home.dir.display()
        ),
    )
    .unwrap();
    let reply = home.ok(&["update-checker", "check"]);
    assert_eq!(reply["rpms"][0]["name"], "editor", "{reply}");
    assert_eq!(reply["rpms"][0]["evr"], "2-1");
    assert_eq!(reply["rpms"][0]["security"], true);
    assert_eq!(reply["flatpaks"][0]["installation"], "User");
    assert_eq!(reply["flatpaks"][0]["commit"], "123456789abc");
    assert_eq!(reply["flatpaks"][0]["security"], Value::Null);
    assert_eq!(reply["unreadable"], serde_json::json!([]), "{reply}");
    assert_eq!(reply["stopped"], false);
}

#[test]
fn document_converter_splits_a_pdf_into_a_new_file() {
    let home = Home::new("document-converter", "");
    let qpdf = home.dir.join("qpdf");
    write_script(
        &qpdf,
        "#!/bin/sh\nset -eu\ntest \"$1 $2 $4 $5\" = \"--empty --pages 2-3 --\"\ntest \"$(cat \"$3\")\" = original\nprintf 'selected' > \"$6\"\n",
    );
    for name in ["pdftk", "img2pdf", "ebook-convert"] {
        write_script(&home.dir.join(name), "#!/bin/sh\nexit 99\n");
    }
    fs::write(
        home.dir.join("config.toml"),
        format!(
            "[document-converter]\noutput_folder = \"{0}/output\"\nqpdf_path = \"{0}/qpdf\"\npdftk_path = \"{0}/pdftk\"\nimg2pdf_path = \"{0}/img2pdf\"\nebook_convert_path = \"{0}/ebook-convert\"\njob_memory_days = 1\n",
            home.dir.display()
        ),
    )
    .unwrap();
    let input = home.dir.join("input.pdf");
    fs::write(&input, "original").unwrap();
    let reply = home.ok(&[
        "document-converter",
        "split",
        input.to_str().unwrap(),
        "2-3",
        "selection.pdf",
    ]);
    let output = home.dir.join("output/selection.pdf");
    assert_eq!(reply, serde_json::json!({"path": output, "bytes": 8}));
    assert_eq!(fs::read_to_string(output).unwrap(), "selected");
    assert_eq!(fs::read_to_string(input).unwrap(), "original");
}

#[test]
fn playback_log_records_a_player_report_and_shows_where_to_resume() {
    let home = Home::new("playback-log", "[playback-log]\njob_memory_days = 1\n");
    let file = home.dir.join("movie.mkv");
    fs::write(&file, b"fake media").unwrap();
    let event = serde_json::to_string(&player::Response {
        file: file.clone(),
        action: player::Action::Stopped,
        position_ms: 41_200,
        time_ms: 1_700_000_000_000,
        warnings: vec![],
    })
    .unwrap();

    assert_eq!(
        home.ok(&["playback-log", "record", &event]),
        serde_json::json!({"Recorded": {"id": 1}})
    );
    assert_eq!(
        home.ok(&["playback-log", "unfinished"]),
        serde_json::json!({"Unfinished": {"entries": [{"file": file, "position_ms": 41_200}]}})
    );
    assert_eq!(
        home.ok_with_input(&["playback-log", "delete", "1"], b"y\n"),
        serde_json::json!({"Deleted": {"count": 1}})
    );
    assert_eq!(
        home.ok(&["playback-log", "history"]),
        serde_json::json!({"History": {"entries": []}})
    );
}

#[test]
fn player_reports_playback_activity_through_the_registered_command() {
    let home = Home::new("player", "");
    let library = home.dir.join("fake-mpv.so");
    {
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        fake_mpv_build::build(&library);
    }
    fs::write(
        home.dir.join("config.toml"),
        format!(
            "[player]\nlibmpv_path = {:?}\njob_memory_days = 1\n",
            library.to_str().unwrap()
        ),
    )
    .unwrap();
    let media = home.dir.join("media.mkv");
    fs::write(&media, "timeline").unwrap();
    let lyrics = home.dir.join("lyrics.lrc");
    fs::write(&lyrics, "[00:01.00] words").unwrap();

    let mut stream = home.stream(&[
        "player",
        "play",
        media.to_str().unwrap(),
        "1234",
        "--lyrics",
        lyrics.to_str().unwrap(),
    ]);
    for (action, position) in [
        (serde_json::json!("Played"), 1234),
        (serde_json::json!("Paused"), 1734),
        (serde_json::json!("Played"), 1734),
        (serde_json::json!({"Skipped": {"from_ms": 1734}}), 10125),
    ] {
        let event = stream.next_result(Duration::from_secs(10), || {});
        assert_eq!(event["result"]["action"], action, "{event}");
        assert_eq!(event["result"]["position_ms"], position);
        assert_eq!(event["result"]["file"], media.to_str().unwrap());
    }
    let mut final_reply = String::new();
    loop {
        match stream.lines.recv_timeout(Duration::from_secs(10)) {
            Ok(line) => final_reply.push_str(&line),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(error) => panic!("player reply: {error}"),
        }
    }
    assert!(stream.child.wait().unwrap().success());
    let final_reply: Value = serde_json::from_str(&final_reply).unwrap();
    assert_eq!(final_reply["action"], "Stopped");
    assert_eq!(final_reply["position_ms"], 45125);
    assert_eq!(final_reply["warnings"], serde_json::json!([]));
}

#[test]
fn media_converter_converts_a_local_file_with_fake_tools() {
    let home = Home::new("media-converter", "");
    write_script(
        &home.dir.join("ffprobe"),
        r#"#!/bin/sh
printf '%s\n' '{"streams":[{"index":0,"codec_type":"video"}]}'
"#,
    );
    write_script(
        &home.dir.join("ffmpeg"),
        r#"#!/bin/sh
set -eu
seen=no
for arg do
    case "$arg" in scale=32:24) seen=yes;; esac
done
test "$seen" = yes
printf 'new image' > "$arg"
"#,
    );
    fs::write(
        home.dir.join("config.toml"),
        format!(
            "[media-converter]\nfolder = \"{0}/out\"\nffmpeg = \"{0}/ffmpeg\"\nffprobe = \"{0}/ffprobe\"\njob_memory_days = 1\n",
            home.dir.display()
        ),
    ).unwrap();
    let input = home.dir.join("input.png");
    let output = home.dir.join("out/small.webp");
    fs::write(&input, b"original image").unwrap();

    let reply = home.ok(&[
        "media-converter",
        "convert",
        input.to_str().unwrap(),
        "small.webp",
        "--size",
        "32x24",
    ]);
    assert_eq!(reply["files"], serde_json::json!([output]));
    assert_eq!(reply["skipped"], serde_json::json!([]));
    assert_eq!(fs::read(output).unwrap(), b"new image");
    assert_eq!(fs::read(input).unwrap(), b"original image");
}

#[test]
fn encrypter_round_trips_a_local_file() {
    let home = Home::new("encrypter", "[encrypter]\njob_memory_days = 1\n");
    let source = home.dir.join("input");
    let bytes = b"local file with a binary byte: \xff";
    fs::write(&source, bytes).unwrap();

    let input = b"test passphrase\ny\n";
    let encrypted = home.ok_with_input(&["encrypter", "encrypt", source.to_str().unwrap()], input);
    let encrypted = encrypted["file"].as_str().unwrap();
    assert!(PathBuf::from(encrypted).starts_with(home.dir.join("encrypter/output")));
    assert!(
        fs::read(encrypted)
            .unwrap()
            .starts_with(b"age-encryption.org/v1\n")
    );

    let decrypted = home.ok_with_input(&["encrypter", "decrypt", encrypted], input);
    assert_eq!(
        fs::read(decrypted["file"].as_str().unwrap()).unwrap(),
        bytes
    );
    assert_eq!(fs::read(source).unwrap(), bytes);
}

#[test]
fn loudness_meter_measures_a_local_file_with_a_fake_decoder() {
    let home = Home::new("loudness-meter", "");
    let tool = home.dir.join("ffmpeg");
    write_script(
        &tool,
        r#"#!/bin/sh
set -eu
test "$(cat "${10}")" = "fake recording"
cat >&2 <<'REPORT'
[Parsed_ebur128_1 @ address] t: 0.399977 TARGET:-23 LUFS M: -23.4 S:-120.7 I:-23.4 LUFS
[Parsed_silencedetect_2 @ address] silence_start: 0.5
[Parsed_silencedetect_2 @ address] silence_end: 1.0 | silence_duration: 0.5
[Parsed_ebur128_1 @ address] Summary:
  Integrated loudness:
    I: -23.4 LUFS
  Loudness range:
    LRA: 0.0 LU
REPORT
"#,
    );
    fs::write(
        home.dir.join("config.toml"),
        format!("[loudness-meter]\nffmpeg = {:?}\n", tool.to_str().unwrap()),
    )
    .unwrap();
    let input = home.dir.join("recording.wav");
    fs::write(&input, "fake recording").unwrap();

    let reply = home.ok(&["loudness-meter", "measure", input.to_str().unwrap()]);
    assert_eq!(
        reply,
        serde_json::json!({
            "integrated_lufs": -23.4,
            "loudness_range_lu": 0.0,
            "timeline": [
                {"offset_ms": 400, "momentary_lufs": -23.4, "short_term_lufs": null}
            ],
            "silences": [{"start_offset_ms": 500, "end_offset_ms": 1000}]
        })
    );
    assert_eq!(fs::read_to_string(input).unwrap(), "fake recording");
}

#[test]
fn barcode_reader_returns_qr_contents_through_the_registered_command() {
    let home = Home::new("barcode-reader", "[barcode-reader]\n");
    let image = home.dir.join("qr.png");
    let bytes = include_bytes!("../../../images/barcode-reader/src/fixtures/qr.png");
    fs::write(&image, bytes).unwrap();

    let reply = home.ok(&["barcode-reader", "read", image.to_str().unwrap()]);
    assert_eq!(
        reply,
        serde_json::json!({
            "codes": [{"format": "qrcode", "text": "https://example.invalid/"}],
            "stopped": false
        }),
    );
    assert_eq!(fs::read(image).unwrap(), bytes);
}

#[test]
fn scene_splitter_reports_cuts_from_local_video() {
    let home = Home::new("scene-splitter", "");
    let tool = home.dir.join("ffmpeg");
    write_script(
        &tool,
        r#"#!/bin/sh
set -eu
test "${9##*/}" = "clip.mkv"
test -f "$9"
printf '%s\n' 'frame:0 pts:0 pts_time:0' 'lavfi.scene_score=0' \
    'frame:1 pts:500 pts_time:0.5' 'lavfi.scene_score=0.4' \
    'frame:2 pts:1234 pts_time:1.234' 'lavfi.scene_score=0.8'
"#,
    );
    fs::write(
        home.dir.join("config.toml"),
        format!(
            "[scene-splitter]\nffmpeg = {:?}\nthreshold = \"0.5\"\n",
            tool.to_str().unwrap(),
        ),
    )
    .unwrap();
    let video = home.dir.join("clip.mkv");
    fs::write(&video, "original video").unwrap();

    let reply = home.ok(&["scene-splitter", "detect", video.to_str().unwrap()]);
    assert_eq!(
        reply,
        serde_json::json!({"scene_starts_ms": [0, 1234], "warnings": [], "stopped": false}),
    );
    assert_eq!(fs::read_to_string(video).unwrap(), "original video");
}

#[test]
fn ocr_reads_text_and_line_positions_through_the_registered_command() {
    let home = Home::new("ocr", "");
    write_script(
        &home.dir.join("tesseract"),
        r#"#!/bin/sh
set -eu
[ "$*" = 'stdin stdout -l deu tsv' ]
[ "$(cat)" = 'fake image' ]
printf 'level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n'
printf '4\t1\t1\t1\t1\t0\t8\t12\t40\t9\t-1\t\n'
printf '5\t1\t1\t1\t1\t1\t8\t12\t40\t9\t95\tHallo\n'
"#,
    );
    fs::write(
        home.dir.join("config.toml"),
        format!(
            "[ocr]\ntesseract_path = \"{}/tesseract\"\nlanguage = \"deu\"\n",
            home.dir.display()
        ),
    )
    .unwrap();
    let image = home.dir.join("input.png");
    fs::write(&image, "fake image").unwrap();

    let reply = home.ok(&["ocr", "read", image.to_str().unwrap()]);
    assert_eq!(
        reply,
        serde_json::json!({
            "text": "Hallo",
            "lines": [{"text": "Hallo", "page": 0, "left": 8, "top": 12, "width": 40, "height": 9}]
        })
    );
    assert_eq!(fs::read_to_string(image).unwrap(), "fake image");
}

#[test]
fn duplicate_finder_reports_look_alikes_and_hard_links() {
    let home = Home::new("duplicate-finder", "");
    write_script(
        &home.dir.join("ffprobe"),
        r#"#!/bin/sh
printf '%s\n' '{"streams":[{"index":0,"codec_type":"video"}]}'
"#,
    );
    write_script(
        &home.dir.join("ffmpeg"),
        r#"#!/bin/sh
set -eu
for arg do :; done
{
    printf 'P6\n8 8\n255\n'
    i=0
    while [ "$i" -lt 64 ]; do
        printf 'rgb'
        i=$((i+1))
    done
} > "$arg"
"#,
    );
    fs::write(
        home.dir.join("config.toml"),
        format!(
            "[duplicate-finder]\nstrictness = \"look-alike\"\nsimilarity = 100\nffmpeg = \"{0}/ffmpeg\"\nffprobe = \"{0}/ffprobe\"\n",
            home.dir.display()
        ),
    )
    .unwrap();
    let a = home.dir.join("a.ppm");
    let b = home.dir.join("b.ppm");
    let link = home.dir.join("link.ppm");
    let original = b"P6\n1 1\n255\nrgb";
    fs::write(&a, original).unwrap();
    fs::write(&b, b"P6\n2 1\n255\nrgbrgb").unwrap();
    fs::hard_link(&a, &link).unwrap();

    let reply = home.ok(&[
        "duplicate-finder",
        "find",
        b.to_str().unwrap(),
        link.to_str().unwrap(),
        a.to_str().unwrap(),
    ]);
    assert_eq!(reply["groups"], serde_json::json!([[a, b]]));
    assert_eq!(reply["hard_links"], serde_json::json!([[a, link]]));
    assert_eq!(reply["skipped"], serde_json::json!([]));
    assert_eq!(fs::read(a).unwrap(), original);
}

#[test]
fn crash_reporter_saves_a_local_report_from_a_watchdog_signal() {
    let home = Home::new("crash-reporter", "");
    fs::create_dir(home.dir.join("system-logs")).unwrap();
    fs::create_dir(home.dir.join("cores")).unwrap();
    fs::write(
        home.dir.join("system-logs/syslog"),
        "<34>1 1970-01-01T00:00:59Z host demo 42 id - before the crash\n",
    )
    .unwrap();
    fs::write(home.dir.join("cores/core.demo.1000.boot.42.60000000"), "").unwrap();
    write_script(
        &home.dir.join("dmesg"),
        "#!/bin/sh\nprintf '%s\\n' 'kern :err : 1970-01-01T00:01:00+00:00 demo[42]: segfault at 0'\n",
    );
    write_script(&home.dir.join("journalctl"), "#!/bin/sh\n");
    fs::write(
        home.dir.join("config.toml"),
        format!(
            "[crash-reporter]\nlog_dir = \"{0}/system-logs\"\ndmesg_path = \"{0}/dmesg\"\njournalctl_path = \"{0}/journalctl\"\ncoredump_dir = \"{0}/cores\"\ncrate_logs_dir = \"{0}/crate-logs\"\njob_memory_days = 7\n",
            home.dir.display(),
        ),
    ).unwrap();
    let signal = r#"{"program":"demo","pid":42,"time_ms":60000,"source":"kernel","kind":"segfault","detail":"demo[42]: segfault at 0"}"#;
    let reply = home.ok(&["crash-reporter", "report", signal]);
    assert_eq!(reply["report"]["occurrences"], 1);
    assert_eq!(reply["report"]["core_dumped"], true);
    assert_eq!(reply["report"]["kernel_message"], "demo[42]: segfault at 0");
    assert_eq!(reply["report"]["logs"][0]["message"], "before the crash");
    assert_eq!(reply["warnings"], serde_json::json!([]));
    let path = PathBuf::from(reply["report_path"].as_str().unwrap());
    assert!(path.starts_with(home.dir.join("crash-reporter/reports")));
    let saved: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(saved["report"], reply["report"]);
}

#[test]
fn secret_finder_scans_a_local_file_and_returns_only_a_prefix() {
    let home = Home::new("secret-finder", "[secret-finder]\n");
    let path = home.dir.join("sample.txt");
    let secret = format!("ghp_{}", "Zx8Qp2Lm7Rt4Vn9Ks1Wd6Hy3Bc5Fg0Ju2EaT");
    let content = format!("example\nkey={secret}\n");
    fs::write(&path, &content).unwrap();
    fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();

    let reply = home.ok(&["secret-finder", "scan", path.to_str().unwrap()]);
    assert_eq!(
        reply,
        serde_json::json!({
            "findings": [{"kind": "github-pat", "line": 2, "column": 5, "prefix": "ghp_"}],
            "warnings": [],
            "stopped": false,
            "exposure": {
                "readable_by_others": false,
                "in_git_repo": false,
                "tracked_by_git": null,
                "synced_folder": null,
            },
        }),
    );
    assert_eq!(fs::read_to_string(path).unwrap(), content);
}

#[test]
fn attachment_saver_saves_a_parsed_local_email_attachment() {
    let parser = Home::new("mail-parser", "");
    let home = Home::new(
        "attachment-saver",
        "[attachment-saver]\njob_memory_days = 1\n",
    );
    let email = parser.dir.join("local.eml");
    fs::write(
        &email,
        concat!(
            "Message-ID: <local@example.invalid>\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: multipart/mixed; boundary=local\r\n\r\n",
            "--local\r\nContent-Type: text/plain\r\n\r\nHello\r\n",
            "--local\r\nContent-Type: application/octet-stream\r\n",
            "Content-Disposition: attachment; filename=sample.bin\r\n",
            "Content-Transfer-Encoding: base64\r\n\r\nAAH/\r\n",
            "--local--\r\n",
        ),
    )
    .unwrap();
    let parsed = parser.ok(&["mail-parser", "parse", email.to_str().unwrap()]);
    let input = home.dir.join("parsed.json");
    fs::write(&input, serde_json::to_vec(&parsed).unwrap()).unwrap();

    let reply = home.ok(&[
        "attachment-saver",
        "save",
        "<local@example.invalid>",
        input.to_str().unwrap(),
    ]);
    let path = PathBuf::from(reply["files"][0].as_str().unwrap());
    assert!(path.starts_with(home.dir.join("attachment-saver/messages")));
    assert_eq!(path.file_name().unwrap(), "sample.bin");
    assert_eq!(fs::read(&path).unwrap(), [0, 1, 255]);
    assert_eq!(
        fs::read_to_string(path.with_file_name(".message-id")).unwrap(),
        "<local@example.invalid>"
    );
    assert_eq!(reply["warnings"], serde_json::json!([]));
    assert_eq!(reply["stopped"], false);
}

#[test]
fn invoice_reader_checks_receipt_through_the_registered_command() {
    let facts = serde_json::json!({
        "sender": {"value": "Cafe", "source": {"line": 1, "quote": "Cafe"}},
        "date": {"value": "2024-02-29", "source": {"line": 2, "quote": "29/02/2024"}},
        "total": {"value": {"units": 250, "scale": 2}, "source": {"line": 4, "quote": "2.50"}},
        "vat": null,
        "items": [{
            "description": {"value": "Tea", "source": {"line": 3, "quote": "Tea"}},
            "amount": {"value": {"units": 250, "scale": 2}, "source": {"line": 3, "quote": "2.50"}}
        }]
    });
    let body = serde_json::json!({"done": true, "response": facts.to_string()}).to_string();
    let (url, server) = serve_json(body);
    let address = url.trim_start_matches("http://").trim_end_matches('/');
    let home = Home::new(
        "invoice-reader",
        &format!("[invoice-reader]\nmodel_address = {address:?}\nmodel = \"fake-model\"\n"),
    );
    let receipt = "Cafe\n29/02/2024\nTea 2.50\nTotal 2.50";
    let reply = home.ok(&["invoice-reader", "read", receipt]);
    server.join().unwrap();

    assert_eq!(reply["unsure"], false);
    assert_eq!(reply["sender"]["value"], "Cafe");
    assert_eq!(reply["date_ms"]["value"], 1_709_164_800_000_i64);
    assert_eq!(reply["total"]["value"]["units"], 250);
    assert_eq!(reply["total"]["source"]["line"], 4);
    assert_eq!(reply["items"][0]["description"]["value"], "Tea");
}

#[test]
fn keyword_extractor_returns_labels_from_a_local_model() {
    let labels = serde_json::json!({
        "words": [{ "label": "refund", "weight": 0.8 }],
        "topics": [{ "label": "income tax", "weight": 1.0 }]
    });
    let chunk = serde_json::json!({ "response": labels.to_string(), "done": true });
    let (url, server) = serve_json(format!("{chunk}\n"));
    let port: u16 = url
        .trim_end_matches('/')
        .rsplit_once(':')
        .unwrap()
        .1
        .parse()
        .unwrap();
    let home = Home::new(
        "keyword-extractor",
        &format!("[keyword-extractor]\nmodel_port = {port}\nmodel = \"fake:local\"\n"),
    );
    let output = home.ok(&[
        "keyword-extractor",
        "extract",
        "--model",
        "My tax refund arrived.",
    ]);
    server.join().unwrap();
    assert_eq!(output["words"], labels["words"]);
    assert_eq!(output["topics"], labels["topics"]);
    assert_eq!(output["warnings"], serde_json::json!([]));
}

#[test]
fn camera_capture_takes_a_photo_with_a_fake_camera_and_tool() {
    let home = Home::new("camera-capture", "");
    let tool = home.dir.join("ffmpeg");
    let camera = home.dir.join("fake-camera");
    fs::write(&camera, "fake sensor").unwrap();
    write_script(
        &tool,
        r#"#!/bin/sh
set -eu
test "$(cat "$9")" = "fake sensor"
test "${18}" = mjpeg
for output do :; done
printf 'fake photo' > "$output"
"#,
    );
    fs::write(
        home.dir.join("config.toml"),
        format!(
            "[camera-capture]\nffmpeg = {:?}\ncamera_device = {:?}\njob_memory_days = 7\ncapture_timeout_ms = 5000\n",
            tool.to_str().unwrap(),
            camera.to_str().unwrap(),
        ),
    )
    .unwrap();

    let reply = home.ok(&["camera-capture", "photo"]);
    let capture = PathBuf::from(reply["path"].as_str().unwrap());
    assert_eq!(
        capture.parent(),
        Some(home.dir.join("camera-capture").as_path())
    );
    assert_eq!(capture.extension().unwrap(), "jpg");
    assert_eq!(fs::read(capture).unwrap(), b"fake photo");
}
