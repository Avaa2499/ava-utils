use super::*;
use au_core::TestCtx;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

// Keep a process from inheriting another test's open fake executable.
static MONITOR_LOCK: Mutex<()> = Mutex::new(());

const DEVICE: &str = "/devices/usb1/1-2";

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("au-usb-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => break path,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create USB test folder: {error}"),
            }
        };
        let mut ctx = TestCtx::new(root.join("data"));
        for (key, name) in [
            ("udevadm_path", "monitor"),
            ("sysfs_root", "sys"),
            ("mountinfo_path", "mountinfo"),
        ] {
            ctx.settings
                .insert(key.into(), root.join(name).to_str().unwrap().into());
        }
        Self(ctx)
    }

    fn root(&self) -> &Path {
        self.0.data_dir.parent().unwrap()
    }

    fn write(&self, name: &str, content: impl AsRef<[u8]>) {
        let path = self.root().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn monitor(&self, body: &str) {
        let _guard = MONITOR_LOCK.lock().unwrap();
        self.write("monitor", format!("#!/bin/sh\n{body}\n"));
        fs::set_permissions(
            self.root().join("monitor"),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
    }

    fn events(&self, events: &str) {
        self.monitor(&format!("cat <<'EVENTS'\n{events}\nEVENTS"));
    }

    fn block(&self, relative_path: &str, name: &str, dev: &str) {
        let path = format!("sys{DEVICE}/{relative_path}");
        self.write(&format!("{path}/dev"), dev);
        let class = self.root().join("sys/class/block");
        fs::create_dir_all(&class).unwrap();
        symlink(self.root().join(path), class.join(name)).unwrap();
    }

    fn call(&mut self) -> Result<Response, Error> {
        let _guard = MONITOR_LOCK.lock().unwrap();
        run(Request::Watch, &mut self.0)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(self.root()).unwrap();
    }
}

fn event(action: &str, kind: &str, path: &str, properties: &str) -> String {
    format!(
        "UDEV  [1.0] {action} {path} (usb)\nACTION={action}\nSUBSYSTEM=usb\nDEVTYPE={kind}\nDEVPATH={path}\n{properties}\n"
    )
}

#[test]
fn reports_usb_add_and_remove_with_storage_details() {
    let mut scratch = Scratch::new();
    scratch.write(&format!("sys{DEVICE}/product"), "Travel Drive\n");
    scratch.block("block/sda", "sda", "8:0");
    scratch.block("block/sda/sda1", "sda1", "8:1");
    scratch.block("1-2.1/block/sdb", "sdb", "8:16");
    scratch.write(&format!("sys{DEVICE}/1-2.1/idVendor"), "abcd");
    scratch.write(&format!("sys{DEVICE}/block/sda/size"), "12000000000\n");
    scratch.write(&format!("sys{DEVICE}/block/sda/sda1/partition"), "1");
    scratch.write(
        "mountinfo",
        concat!(
            "10 1 8:1 / /media/Travel\\040Drive rw - ext4 /dev/sda1 rw\n",
            "11 1 8:1 / /media/Travel\\040Drive rw - ext4 /dev/sda1 rw\n",
            "12 1 8:16 / /media/Other rw - ext4 /dev/sdb rw\n",
            "13 1 8:0 / /media/Raw\\134Disk rw - ext4 /dev/sda rw\n",
        ),
    );
    scratch.events(&format!(
        "monitor header\n\n{}{}{}{}",
        event("add", "usb_interface", DEVICE, ""),
        event("bind", "usb_device", DEVICE, ""),
        event("add", "usb_device", DEVICE, ""),
        event("remove", "usb_device", DEVICE, ""),
    ));
    scratch.0.stop_after_emits = Some(2);

    assert_eq!(
        scratch.call().unwrap(),
        Response::Stopped { warnings: vec![] }
    );
    assert_eq!(scratch.0.emitted.len(), 2);
    for (response, action) in scratch
        .0
        .emitted
        .iter()
        .zip([Action::PluggedIn, Action::Removed])
    {
        let Response::Event(event) = response else {
            panic!("expected event")
        };
        assert_eq!(event.action, action);
        assert_eq!(event.device_path, Path::new(DEVICE));
        assert_eq!(event.name, "Travel Drive");
        assert_eq!(event.size_bytes, Some(6_144_000_000_000));
        assert_eq!(
            event.mount_paths,
            [
                PathBuf::from(r"/media/Raw\Disk"),
                "/media/Travel Drive".into()
            ]
        );
        assert!(event.time_ms > 1_000_000_000_000);
        assert!(event.warnings.is_empty());
    }
    assert_eq!(
        scratch
            .0
            .logs
            .iter()
            .filter(|log| log.level == Level::Info)
            .count(),
        2
    );
    assert!(scratch.0.progress_calls >= 12);
}

#[test]
fn reports_devices_without_block_storage_and_starts_fresh_on_retry() {
    let mut scratch = Scratch::new();
    fs::create_dir_all(scratch.root().join("sys/devices/usb1/1-2")).unwrap();
    scratch.0.stop_after_emits = Some(1);
    for model in ["Controller", "Phone"] {
        scratch.0.emitted.clear();
        scratch.events(&event(
            "add",
            "usb_device",
            DEVICE,
            &format!("ID_MODEL={model}\n"),
        ));
        scratch.call().unwrap();
        let Response::Event(event) = &scratch.0.emitted[0] else {
            panic!("expected event")
        };
        assert_eq!(event.name, model);
        assert_eq!(event.size_bytes, None);
        assert!(event.mount_paths.is_empty());
        assert!(event.warnings.is_empty());
    }
    assert!(!scratch.0.data_dir.join("jobs").exists());
}

#[test]
fn reports_removal_without_a_prior_add() {
    let mut scratch = Scratch::new();
    scratch.events(&event("remove", "usb_device", DEVICE, ""));
    scratch.0.stop_after_emits = Some(1);
    scratch.call().unwrap();
    let Response::Event(event) = &scratch.0.emitted[0] else {
        panic!("expected event")
    };
    assert_eq!(event.action, Action::Removed);
    assert_eq!(event.name, "1-2");
    assert_eq!(event.size_bytes, None);
    assert!(event.mount_paths.is_empty());
}

#[test]
fn reports_unreadable_metadata_and_skips_invalid_usb_path() {
    let mut scratch = Scratch::new();
    scratch.write(&format!("sys{DEVICE}/product"), [0xff]);
    scratch.block("block/sda", "sda", "8:0");
    scratch.write(
        &format!("sys{DEVICE}/block/sda/size"),
        "18446744073709551615",
    );
    scratch.events(&format!(
        "{}{}",
        event("add", "usb_device", "/devices/../outside", ""),
        event(
            "add",
            "usb_device",
            DEVICE,
            "ID_MODEL_FROM_DATABASE=Drive\n"
        ),
    ));
    scratch.0.stop_after_emits = Some(1);
    scratch.call().unwrap();
    let Response::Event(event) = &scratch.0.emitted[0] else {
        panic!("expected event")
    };
    assert_eq!(event.name, "Drive");
    assert_eq!(event.size_bytes, None);
    assert_eq!(event.warnings.len(), 4);
    assert_eq!(
        scratch
            .0
            .logs
            .iter()
            .filter(|log| log.level == Level::Yellow)
            .count(),
        4
    );
}

#[test]
fn rejects_bad_values_for_every_setting() {
    let mut scratch = Scratch::new();
    for key in ["udevadm_path", "sysfs_root", "mountinfo_path"] {
        let original = scratch
            .0
            .settings
            .insert(key.into(), "relative".into())
            .unwrap();
        assert!(matches!(scratch.call(), Err(Error::InvalidSetting { name, .. }) if name == key));
        scratch.0.settings.insert(key.into(), original);
    }
}

#[test]
fn returns_error_when_monitor_cannot_start() {
    let mut scratch = Scratch::new();
    assert!(
        matches!(scratch.call(), Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound)
    );
}

#[test]
fn returns_error_when_monitor_exits() {
    let mut scratch = Scratch::new();
    scratch.monitor("exit 4");
    assert!(
        matches!(scratch.call(), Err(Error::Io(error)) if error.kind() == io::ErrorKind::UnexpectedEof)
    );
}

#[test]
fn clears_old_temp_files_even_when_already_stopping() {
    let mut scratch = Scratch::new();
    for name in [
        ".output.tmp-old",
        ".output.tmp-new",
        "output.tmp-old",
        ".output.tmp-",
    ] {
        scratch.write(&format!("data/{name}"), "");
    }
    for name in [".output.tmp-old", "output.tmp-old", ".output.tmp-"] {
        fs::File::options()
            .write(true)
            .open(scratch.0.data_dir.join(name))
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3601))
            .unwrap();
    }
    symlink("/nowhere", scratch.0.data_dir.join(".link.tmp-old")).unwrap();
    scratch.0.stop_after_emits = Some(0);
    scratch.0.settings.clear();
    assert_eq!(
        scratch.call().unwrap(),
        Response::Stopped { warnings: vec![] }
    );
    assert!(!scratch.0.data_dir.join(".output.tmp-old").exists());
    assert_eq!(fs::read_dir(&scratch.0.data_dir).unwrap().count(), 4);
    assert_eq!(scratch.0.logs.len(), 1);
    assert_eq!(scratch.0.logs[0].level, Level::Info);
}
