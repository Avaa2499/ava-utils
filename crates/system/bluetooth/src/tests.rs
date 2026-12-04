use super::*;
use crate::fake_bluez::{Bluez, Bus, DEVICE_PATH};
use au_core::TestCtx;
use std::fs::{File, FileTimes};
use std::os::unix::net::UnixListener;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Instant, SystemTime};

static TOOL_ACCESS: Mutex<()> = Mutex::new(());

fn context(folder: &tempfile::TempDir, address: &str) -> TestCtx<Response> {
    TestCtx::new(folder.path()).with_setting("bus_address", address)
}

#[test]
fn lists_paired_and_nearby_devices_fresh_for_the_same_job() {
    let folder = tempfile::tempdir().unwrap();
    let fake = Bluez::new(folder.path(), &TOOL_ACCESS);
    let mut ctx = context(&folder, &fake.bus.address);
    for connected in [true, false] {
        fake.connected.store(connected, Ordering::Relaxed);
        let Response::Listed { devices, warnings } = run(Request::List, &mut ctx).unwrap() else {
            panic!("expected device list");
        };
        assert_eq!(devices.len(), 2);
        assert_eq!(
            devices[0],
            Device {
                path: DEVICE_PATH.into(),
                address: "00:11:22:33:44:55".into(),
                name: Some("Headset".into()),
                paired: true,
                connected,
                battery_percent: Some(73),
            }
        );
        let nearby = &devices[1];
        assert!(!nearby.paired && !nearby.connected);
        assert_eq!(nearby.name.as_deref(), Some("Nearby"));
        assert_eq!(nearby.battery_percent, None);
        assert_eq!(warnings.len(), 2);
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("battery percentage"))
        );
        assert!(warnings.iter().any(|warning| warning.contains("dev_bad")));
    }
    assert_eq!(fake.reads.load(Ordering::Relaxed), 2);
    assert_eq!(ctx.progress_calls, 6);
    assert_eq!(ctx.logs.len(), 4);
    assert!(ctx.logs.iter().all(|line| line.level == Level::Yellow));
    assert!(!folder.path().join("jobs").exists());
}

fn emit_change(fake: &Bluez, property: &str, value: OwnedValue) {
    fake.service
        .emit_signal(
            None::<&str>,
            DEVICE_PATH,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            &(
                DEVICE,
                HashMap::from([(property, value)]),
                Vec::<String>::new(),
            ),
        )
        .unwrap();
}

#[test]
fn emits_both_connection_states_without_polling() {
    let folder = tempfile::tempdir().unwrap();
    let fake = Bluez::new(folder.path(), &TOOL_ACCESS);
    for connected in [false, true] {
        fake.connected.store(!connected, Ordering::Relaxed);
        let reads = fake.reads.load(Ordering::Relaxed);
        let mut ctx = context(&folder, &fake.bus.address);
        ctx.stop_after_emits = Some(1);
        thread::scope(|scope| {
            let watcher = scope.spawn(|| run(Request::Watch, &mut ctx));
            // Ignore unrelated property signals while the listener starts.
            for _ in 0..3 {
                emit_change(&fake, "Paired", true.into());
                thread::sleep(Duration::from_millis(40));
            }
            let idle_reads = fake.reads.load(Ordering::Relaxed);
            let deadline = Instant::now() + Duration::from_secs(3);
            while !watcher.is_finished() && Instant::now() < deadline {
                emit_change(&fake, "Connected", connected.into());
                thread::sleep(Duration::from_millis(40));
            }
            if !watcher.is_finished() {
                fake.service.release_name(BLUEZ).unwrap();
            }
            assert_eq!(
                watcher.join().unwrap().unwrap(),
                Response::Stopped { warnings: vec![] }
            );
            assert_eq!(idle_reads, reads);
        });
        let [Response::ConnectionChanged(device)] = ctx.emitted.as_slice() else {
            panic!("expected one connection event");
        };
        assert_eq!(device.path, DEVICE_PATH);
        assert_eq!(device.connected, connected);
        assert_eq!(device.battery_percent, Some(73));
        assert_eq!(ctx.progress_calls, 1);
    }
}

#[test]
fn reports_bluez_exit_during_watch() {
    let folder = tempfile::tempdir().unwrap();
    let fake = Bluez::new(folder.path(), &TOOL_ACCESS);
    let mut ctx = context(&folder, &fake.bus.address);
    thread::scope(|scope| {
        let watcher = scope.spawn(|| run(Request::Watch, &mut ctx));
        let deadline = Instant::now() + Duration::from_secs(3);
        while fake.reads.load(Ordering::Relaxed) == 0 && Instant::now() < deadline {
            emit_change(&fake, "Connected", false.into());
            thread::sleep(Duration::from_millis(40));
        }
        fake.service.release_name(BLUEZ).unwrap();
        assert!(matches!(
            watcher.join().unwrap(),
            Err(Error::SignalStreamEnded)
        ));
    });
    assert!(!ctx.emitted.is_empty());
}

#[test]
fn reports_missing_bluez_service() {
    let folder = tempfile::tempdir().unwrap();
    let bus = Bus::new(folder.path(), &TOOL_ACCESS);
    let mut ctx = context(&folder, &bus.address);
    for request in [Request::List, Request::Watch] {
        let error = run(request, &mut ctx).unwrap_err();
        assert!(matches!(error, Error::Bluez(_)));
        assert!(std::error::Error::source(&error).is_some());
        assert!(error.to_string().contains(BLUEZ));
    }
}

#[test]
fn rejects_an_invalid_address() {
    let folder = tempfile::tempdir().unwrap();
    let mut ctx = context(&folder, "bad address");
    let error = run(Request::List, &mut ctx).unwrap_err();
    assert!(matches!(error, Error::InvalidBusAddress(_)));
    assert!(std::error::Error::source(&error).is_some());
    assert!(error.to_string().contains("bus_address"));
}

#[test]
fn times_out_if_the_bus_does_not_complete_the_handshake() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("silent");
    let _listener = UnixListener::bind(&path).unwrap();
    let mut ctx = context(&folder, &format!("unix:path={}", path.display()));
    assert!(matches!(
        run(Request::List, &mut ctx),
        Err(Error::BusTimeout)
    ));
}

#[test]
fn cleans_old_temps_before_stopping_with_default_settings() {
    let folder = tempfile::tempdir().unwrap();
    let mut ctx = TestCtx::new(folder.path());
    ctx.stop_after_emits = Some(0);
    let old = folder.path().join(".read.tmp-old");
    File::create(&old)
        .unwrap()
        .set_times(FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(3601)))
        .unwrap();
    for name in [".read.tmp-young", ".read.tmp-", "regular"] {
        fs::write(folder.path().join(name), "").unwrap();
    }
    assert_eq!(
        run(Request::Watch, &mut ctx).unwrap(),
        Response::Stopped { warnings: vec![] }
    );
    assert!(!old.exists());
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 3);
    assert_eq!(ctx.logs.len(), 1);
    assert_eq!(ctx.logs[0].level, Level::Info);
    assert!(ctx.logs[0].message.contains(".read.tmp-old"));
}
