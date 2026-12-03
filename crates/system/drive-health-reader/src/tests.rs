use super::*;
use au_core::TestCtx;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

static SCRIPT_ACCESS: Mutex<()> = Mutex::new(());

struct Scratch {
    folder: PathBuf,
    ctx: TestCtx<Response>,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let folder = loop {
            let folder = std::env::temp_dir().join(format!(
                "drive-health-reader-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&folder) {
                Ok(()) => break folder,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("{error}"),
            }
        };
        let ctx = TestCtx::new(folder.join("data"))
            .with_setting("busctl_path", folder.join("fake busctl").to_str().unwrap());
        Self { folder, ctx }
    }

    fn fake(&self, body: &str) {
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        let executable = self.folder.join("fake busctl");
        let staging = self.folder.join(".fake-busctl.tmp-script");
        fs::write(
            &staging,
            format!(
                "#!/bin/sh\n[ \"$1 $2 $3 $4 $5 $6\" = '--system --json=short --allow-interactive-authorization=no --timeout=5s call org.freedesktop.UDisks2' ] || exit 99\n{body}\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o700)).unwrap();
        fs::rename(staging, executable).unwrap();
    }

    fn read(&mut self) -> Result<Response, Error> {
        let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        run(Request::Read, &mut self.ctx)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.folder).unwrap();
    }
}

const EMPTY: &str = r#"echo '{"type":"a{oa{sa{sv}}}","data":[{}]}'"#;

const MIXED: &str = r#"
case "$9:$7" in
GetManagedObjects:/org/freedesktop/UDisks2)
    echo '{"type":"a{oa{sa{sv}}}","data":[{
      "/ata":{"org.freedesktop.UDisks2.Drive":{"Model":{"type":"s","data":"SATA"}},"org.freedesktop.UDisks2.Drive.Ata":{"SmartSupported":{"type":"b","data":true},"SmartEnabled":{"type":"b","data":true}}},
      "/nvme":{"org.freedesktop.UDisks2.Drive":{},"org.freedesktop.UDisks2.NVMe.Controller":{}},
      "/usb":{"org.freedesktop.UDisks2.Drive":{}},
      "/block":{"org.freedesktop.UDisks2.Block":{}}
    }]}' ;;
SmartUpdate:/ata)
    shift 9
    [ "$*" = 'a{sv} 2 auth.no_user_interaction b true nowakeup b true' ] ;;
SmartUpdate:/nvme) ;;
GetAll:/ata)
    echo '{"type":"a{sv}","data":[{
      "SmartUpdated":{"type":"t","data":1700000000},
      "SmartNumBadSectors":{"type":"x","data":4294967296},
      "SmartTemperature":{"type":"d","data":303.5},
      "SmartPowerOnSeconds":{"type":"t","data":5400}
    }]}' ;;
GetAll:/nvme)
    echo '{"type":"a{sv}","data":[{
      "SmartUpdated":{"type":"t","data":1700000001},
      "SmartTemperature":{"type":"q","data":310},
      "SmartPowerOnHours":{"type":"t","data":200}
    }]}' ;;
SmartGetAttributes:/ata)
    echo '{"type":"a(ysqiiixia{sv})","data":[[[233,"media-wearout-indicator",0,94,94,0,94,1,{}]]]}' ;;
SmartGetAttributes:/nvme)
    echo '{"type":"a{sv}","data":[{"percent_used":{"type":"y","data":113},"media_errors":{"type":"t","data":0}}]}' ;;
*) exit 99 ;;
esac
"#;

#[test]
fn reads_ata_nvme_and_unknown_drives() {
    let mut scratch = Scratch::new();
    scratch.fake(MIXED);
    let response = scratch.read().unwrap();
    assert_eq!(response.drives.len(), 3);
    let ata = &response.drives[0];
    assert_eq!(ata.model.as_deref(), Some("SATA"));
    assert_eq!(
        ata.smart,
        Some(SmartReadings {
            updated_ms: 1_700_000_000_000,
            bad_sectors: Some(4_294_967_296),
            media_errors: None,
            wear_percent_used: Some(6),
            temperature_kelvin: Some(303.5),
            power_on_hours: Some(1.5),
        })
    );
    assert_eq!(
        response.drives[1].smart,
        Some(SmartReadings {
            updated_ms: 1_700_000_001_000,
            bad_sectors: None,
            media_errors: Some(0),
            wear_percent_used: Some(113),
            temperature_kelvin: Some(310.0),
            power_on_hours: Some(200.0),
        })
    );
    assert_eq!(response.drives[2].object_path, "/usb");
    assert_eq!(response.drives[2].smart, None);
    assert_eq!(response.warnings.len(), 1);
    assert_eq!(scratch.ctx.logs[0].level, Level::Yellow);
    assert!(scratch.ctx.progress_calls >= 5);
    assert!(scratch.ctx.emitted.is_empty());
}

#[test]
fn reads_again_with_the_same_job_id() {
    let mut scratch = Scratch::new();
    scratch.fake(MIXED);
    assert_eq!(scratch.read().unwrap().drives.len(), 3);
    scratch.fake(&MIXED.replace("303.5", "305.0"));
    let result = scratch.read().unwrap();
    assert_eq!(
        result.drives[0].smart.as_ref().unwrap().temperature_kelvin,
        Some(305.0)
    );
    assert_eq!(fs::read_dir(&scratch.ctx.data_dir).unwrap().count(), 0);
}

#[test]
fn keeps_other_drives_when_a_refresh_is_denied() {
    let mut scratch = Scratch::new();
    scratch.fake(&MIXED.replace(
        "SmartUpdate:/nvme) ;;",
        "SmartUpdate:/nvme) echo 'access denied' >&2; exit 1 ;;",
    ));
    let response = scratch.read().unwrap();
    assert!(response.drives[0].smart.is_some());
    assert!(response.drives[1].smart.is_none());
    assert!(
        response
            .warnings
            .iter()
            .any(|warning| warning.contains("/nvme") && warning.contains("access denied"))
    );
}

#[test]
fn keeps_properties_when_attributes_are_unreadable() {
    let mut scratch = Scratch::new();
    scratch.fake(&MIXED.replace(
        r#"echo '{"type":"a{sv}","data":[{"percent_used":{"type":"y","data":113},"media_errors":{"type":"t","data":0}}]}'"#,
        "echo malformed",
    ));
    let response = scratch.read().unwrap();
    let readings = response.drives[1].smart.as_ref().unwrap();
    assert_eq!(readings.power_on_hours, Some(200.0));
    assert_eq!(readings.wear_percent_used, None);
    assert!(
        response
            .warnings
            .iter()
            .any(|warning| warning.contains("/nvme") && warning.contains("SmartGetAttributes"))
    );
}

#[test]
fn treats_ata_sentinels_and_an_overflowing_timestamp_as_unknown() {
    let mut scratch = Scratch::new();
    scratch.fake(
        &MIXED
            .replace("4294967296", "-1")
            .replace("303.5", "0")
            .replace("5400", "0")
            .replace("1700000001", "18446744073709551615"),
    );
    let response = scratch.read().unwrap();
    let ata = response.drives[0].smart.as_ref().unwrap();
    assert_eq!(ata.bad_sectors, None);
    assert_eq!(ata.temperature_kelvin, None);
    assert_eq!(ata.power_on_hours, None);
    assert!(response.drives[1].smart.is_none());
    assert_eq!(response.warnings.len(), 3);
}

#[test]
fn rejects_invalid_executable_paths() {
    let mut scratch = Scratch::new();
    for path in ["", "busctl", "/bad\0path"] {
        scratch
            .ctx
            .settings
            .insert("busctl_path".into(), path.into());
        assert!(matches!(
            scratch.read(),
            Err(Error::InvalidSetting {
                name: "busctl_path",
                ..
            })
        ));
    }
}

#[test]
fn reports_a_missing_executable() {
    let mut scratch = Scratch::new();
    let error = scratch.read().unwrap_err();
    assert!(matches!(error, Error::Io(ref source) if source.kind() == io::ErrorKind::NotFound));
    assert!(std::error::Error::source(&error).is_some());
}

#[test]
fn reports_service_failure_or_invalid_inventory() {
    let mut scratch = Scratch::new();
    scratch.fake("echo 'service unavailable' >&2; exit 1");
    assert!(
        matches!(scratch.read(), Err(Error::UDisks(message)) if message.contains("service unavailable"))
    );
    for reply in ["bad json", r#"{"type":"a{oa{sa{sv}}}","data":[[]]}"#] {
        scratch.fake(&format!("echo '{reply}'"));
        assert!(matches!(
            scratch.read(),
            Err(Error::InvalidReply("GetManagedObjects"))
        ));
    }
}

#[test]
fn cleans_only_old_regular_temp_files() {
    let mut scratch = Scratch::new();
    scratch.fake(EMPTY);
    let logs = scratch.ctx.data_dir.join("logs");
    fs::create_dir(&logs).unwrap();
    let old = logs.join(".reply.tmp-old");
    let young = scratch.ctx.data_dir.join(".reply.tmp-young");
    let unrelated = scratch.ctx.data_dir.join("reply.tmp-old");
    for path in [&old, &unrelated] {
        fs::File::create(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3601))
            .unwrap();
    }
    fs::write(&young, "").unwrap();
    let outside = scratch.folder.join(".outside.tmp-old");
    fs::File::create(&outside)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3601))
        .unwrap();
    let link = scratch.ctx.data_dir.join("external");
    symlink(&scratch.folder, &link).unwrap();

    assert_eq!(scratch.read().unwrap(), Response::default());
    assert!(!old.exists());
    assert!(young.exists());
    assert!(unrelated.exists());
    assert!(outside.exists());
    assert_eq!(scratch.ctx.logs.len(), 1);
    assert_eq!(scratch.ctx.logs[0].level, Level::Info);
}

#[test]
fn returns_early_on_stop() {
    let mut scratch = Scratch::new();
    scratch.ctx.stop_after_emits = Some(0);
    let result = scratch.read().unwrap();
    assert!(result.stopped);
    assert!(result.drives.is_empty());
}
