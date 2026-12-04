//! Test fixture shared with the CLI integration test.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use zbus::blocking::{Connection, connection::Builder};
use zbus::fdo::ManagedObjects;
use zbus::zvariant::{OwnedValue, Str};

pub const DEVICE_PATH: &str = "/org/bluez/hci0/dev_00_11_22_33_44_55";

pub struct Bluez {
    pub bus: Bus,
    pub service: Connection,
    pub connected: Arc<AtomicBool>,
    pub reads: Arc<AtomicUsize>,
}

impl Bluez {
    pub fn new(folder: &Path, access: &Mutex<()>) -> Self {
        let bus = Bus::new(folder, access);
        let connected = Arc::new(AtomicBool::new(true));
        let reads = Arc::new(AtomicUsize::new(0));
        let service = Builder::address(bus.address.as_str())
            .unwrap()
            .name("org.bluez")
            .unwrap()
            .serve_at(
                "/",
                FakeManager {
                    connected: Arc::clone(&connected),
                    reads: Arc::clone(&reads),
                },
            )
            .unwrap()
            .build()
            .unwrap();
        Self {
            bus,
            service,
            connected,
            reads,
        }
    }
}

pub struct Bus {
    pub address: String,
    child: Child,
}

impl Bus {
    pub fn new(folder: &Path, access: &Mutex<()>) -> Self {
        let address = format!("unix:path={}/bus", folder.display());
        let config = folder.join("bus.conf");
        fs::write(
            &config,
            r#"<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow own="*"/>
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
  </policy>
</busconfig>"#,
        )
        .unwrap();
        let mut child = {
            let _access = access.lock().unwrap_or_else(|e| e.into_inner());
            Command::new("dbus-daemon")
                .args(["--nofork", "--print-address=1", "--nosyslog"])
                .arg(format!("--config-file={}", config.display()))
                .arg(format!("--address={address}"))
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let stdout = child.stdout.take().unwrap();
        let bus = Self { address, child };
        let mut ready = String::new();
        BufReader::new(stdout).read_line(&mut ready).unwrap();
        assert!(ready.starts_with(&bus.address), "{ready:?}");
        bus
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct FakeManager {
    connected: Arc<AtomicBool>,
    reads: Arc<AtomicUsize>,
}

#[zbus::interface(name = "org.freedesktop.DBus.ObjectManager")]
impl FakeManager {
    fn get_managed_objects(&self) -> ManagedObjects {
        self.reads.fetch_add(1, Ordering::Relaxed);
        let device = |address: &'static str, paired, connected| {
            HashMap::from([
                ("Address".into(), OwnedValue::from(Str::from(address))),
                ("Paired".into(), OwnedValue::from(paired)),
                ("Connected".into(), OwnedValue::from(connected)),
            ])
        };
        let mut headset = device(
            "00:11:22:33:44:55",
            true,
            self.connected.load(Ordering::Relaxed),
        );
        headset.insert("Alias".into(), OwnedValue::from(Str::from("Headset")));
        let mut nearby = device("AA:BB:CC:DD:EE:FF", false, false);
        nearby.insert("Name".into(), OwnedValue::from(Str::from("Nearby")));
        HashMap::from([
            (
                DEVICE_PATH.try_into().unwrap(),
                HashMap::from([
                    ("org.bluez.Device1".try_into().unwrap(), headset),
                    (
                        "org.bluez.Battery1".try_into().unwrap(),
                        HashMap::from([("Percentage".into(), OwnedValue::from(73_u8))]),
                    ),
                ]),
            ),
            (
                "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF".try_into().unwrap(),
                HashMap::from([
                    ("org.bluez.Device1".try_into().unwrap(), nearby),
                    (
                        "org.bluez.Battery1".try_into().unwrap(),
                        HashMap::from([("Percentage".into(), OwnedValue::from(101_u8))]),
                    ),
                ]),
            ),
            (
                "/org/bluez/hci0/dev_bad".try_into().unwrap(),
                HashMap::from([("org.bluez.Device1".try_into().unwrap(), HashMap::new())]),
            ),
            (
                "/org/bluez/hci0".try_into().unwrap(),
                HashMap::from([("org.bluez.Adapter1".try_into().unwrap(), HashMap::new())]),
            ),
        ])
    }
}
