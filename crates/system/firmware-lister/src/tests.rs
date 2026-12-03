use super::*;
use au_core::TestCtx;
use std::fs::{File, FileTimes};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

// Keep child processes from inheriting an open script writer during spawn.
static SCRIPT_ACCESS: Mutex<()> = Mutex::new(());

struct Scratch {
    root: PathBuf,
    client: PathBuf,
    ctx: TestCtx<Response>,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("firmware-lister-test-{}-{id}", std::process::id(),));
            match fs::create_dir(&path) {
                Ok(()) => break path,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        };
        let client = root.join("fake fwupdmgr");
        let ctx =
            TestCtx::new(root.join("data")).with_setting("fwupdmgr_path", client.to_str().unwrap());
        Self { root, client, ctx }
    }

    fn script(&self, body: &str) {
        let _access = SCRIPT_ACCESS.lock().unwrap();
        let staging = self.root.join(".fwupdmgr.tmp-script");
        // fs::write closes the file before we publish it as an executable.
        fs::write(
            &staging,
            format!(
                "#!/bin/sh\n[ \"$#\" = 3 ] && [ \"$1\" = --json ] && [ \"$2\" = --no-metadata-check ] || exit 99\n{body}\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o700)).unwrap();
        fs::rename(staging, &self.client).unwrap();
    }

    fn reply(&self, inventory: &str, updates: &str) {
        self.script(&format!(
            "case \"$3\" in\nget-devices) printf '%s' '{inventory}' ;;\nget-updates) printf '%s' '{updates}' ;;\n*) exit 99 ;;\nesac"
        ));
    }

    fn list(&mut self) -> Result<Response, Error> {
        let _access = SCRIPT_ACCESS.lock().unwrap();
        run(Request::List, &mut self.ctx)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

const EMPTY: &str = r#"{"Devices":[]}"#;
const BIOS: &str = r#"{"Devices":[{"DeviceId":"bios","Name":"BIOS","Version":"1.0","Flags":["internal","updatable"]}]}"#;

#[test]
fn lists_updatable_devices_with_installed_and_available_versions() {
    let mut scratch = Scratch::new();
    scratch.reply(
        r#"{"Devices":[
            {"DeviceId":"ssd","Name":"SSD","Version":"A01","Flags":["updatable"]},
            {"DeviceId":"bios","Name":"BIOS","Version":"1.0","Flags":["internal","updatable"]},
            {"DeviceId":"sensor","Name":"Sensor","Flags":["internal"]},
            {"DeviceId":"unknown","Name":"Unknown"}
        ]}"#,
        r#"{"Devices":[
            {"DeviceId":"bios","Releases":[{"Version":"2.0"},{"Version":"1.5"}]},
            {"DeviceId":"ssd"},
            {"DeviceId":"sensor","Releases":[{"Version":"3.0"}]}
        ]}"#,
    );
    assert_eq!(
        scratch.list().unwrap(),
        Response {
            devices: vec![
                Device {
                    id: "bios".into(),
                    name: "BIOS".into(),
                    version: "1.0".into(),
                    update_versions: vec!["2.0".into(), "1.5".into()],
                },
                Device {
                    id: "ssd".into(),
                    name: "SSD".into(),
                    version: "A01".into(),
                    update_versions: vec![],
                },
            ],
            warnings: vec![],
        }
    );
    assert_eq!(scratch.ctx.progress_calls, 11);
    assert!(scratch.ctx.emitted.is_empty());
}

#[test]
fn reads_fresh_for_the_same_job_id() {
    let mut scratch = Scratch::new();
    scratch.reply(BIOS, EMPTY);
    assert_eq!(scratch.list().unwrap().devices[0].version, "1.0");
    scratch.reply(&BIOS.replace("1.0", "2.0"), EMPTY);
    assert_eq!(scratch.list().unwrap().devices[0].version, "2.0");
    assert_eq!(fs::read_dir(&scratch.ctx.data_dir).unwrap().count(), 0);
}

#[test]
fn reports_bad_entries_and_keeps_valid_results() {
    let mut scratch = Scratch::new();
    scratch.reply(
        &BIOS.replace("[{", r#"[null,{"Flags":1},{"Flags":["updatable"]},{"#),
        r#"{"Devices":[{},{"DeviceId":"bios","Releases":{}},
            {"DeviceId":"bios","Releases":[{},{"Version":"2.0"}]}]}"#,
    );
    let response = scratch.list().unwrap();
    assert_eq!(response.devices[0].update_versions, ["2.0"]);
    assert_eq!(response.warnings.len(), 6);
    for (log, warning) in scratch.ctx.logs.iter().zip(&response.warnings) {
        assert_eq!(log.level, Level::Yellow);
        assert_eq!(&log.message, warning);
    }
    assert_eq!(scratch.ctx.logs.len(), response.warnings.len());
}

#[test]
fn handles_no_devices_and_no_updates_status() {
    let mut scratch = Scratch::new();
    scratch.script("case \"$3\" in get-devices) exit 2 ;; *) exit 99 ;; esac");
    assert!(scratch.list().unwrap().devices.is_empty());

    scratch.script(&format!(
        "case \"$3\" in get-devices) printf '%s' '{BIOS}' ;; get-updates) exit 2 ;; *) exit 99 ;; esac"
    ));
    assert!(
        scratch.list().unwrap().devices[0]
            .update_versions
            .is_empty()
    );
}

#[test]
fn rejects_invalid_executable_paths() {
    let mut scratch = Scratch::new();
    for path in ["", "relative", "/bad\0path"] {
        scratch
            .ctx
            .settings
            .insert("fwupdmgr_path".into(), path.into());
        assert!(matches!(
            scratch.list(),
            Err(Error::InvalidSetting(value)) if value == path
        ));
    }
}

#[test]
fn reports_missing_executable() {
    let mut scratch = Scratch::new();
    assert!(matches!(
        scratch.list(),
        Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound
    ));
}

#[test]
fn reports_client_failure() {
    let mut scratch = Scratch::new();
    scratch.script("printf 'daemon unavailable' >&2\nexit 1");
    assert!(matches!(
        scratch.list(),
        Err(Error::ClientFailed { query: INVENTORY, status, message })
            if status.code() == Some(1) && message == "daemon unavailable"
    ));
}

#[test]
fn rejects_malformed_output() {
    let mut scratch = Scratch::new();
    scratch.reply("not JSON", EMPTY);
    assert!(matches!(scratch.list(), Err(Error::InvalidJson(_))));
    scratch.reply(BIOS, r#"{"Devices":null}"#);
    assert!(matches!(
        scratch.list(),
        Err(Error::MissingDevices(UPDATES))
    ));
}

#[test]
fn stops_before_running_the_client() {
    let mut scratch = Scratch::new();
    scratch.ctx.stop_after_emits = Some(0);
    // No setting or executable is needed to stop.
    scratch.ctx.settings.clear();
    assert!(matches!(scratch.list(), Err(Error::Stopped)));
}

#[test]
fn cleans_only_old_temp_files() {
    let mut scratch = Scratch::new();
    scratch.reply(EMPTY, EMPTY);
    let data = &scratch.ctx.data_dir;
    let old = data.join(".output.tmp-crashed");
    let young = data.join(".output.tmp-active");
    let other = data.join("keep");
    let directory = data.join(".folder.tmp-crashed");
    let link = data.join(".link.tmp-crashed");
    fs::create_dir(&directory).unwrap();
    fs::write(young.clone(), []).unwrap();
    let age = FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(3_601));
    for path in [&old, &other, &directory] {
        if path != &directory {
            File::create(path).unwrap().set_times(age).unwrap();
        } else {
            File::open(path).unwrap().set_times(age).unwrap();
        }
    }
    std::os::unix::fs::symlink(&other, &link).unwrap();
    scratch.list().unwrap();
    assert!(!old.exists());
    assert!(young.is_file() && other.is_file() && directory.is_dir() && link.is_symlink());
    assert_eq!(scratch.ctx.logs.len(), 1);
    assert_eq!(scratch.ctx.logs[0].level, Level::Info);
    assert!(scratch.ctx.logs[0].message.contains(".output.tmp-crashed"));
}
