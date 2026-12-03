use super::{Drive, Error, Response, SmartReadings, warn};
use au_core::Ctx;
use serde_json::Value;
use std::path::Path;
use std::process::Command;

const SERVICE: &str = "org.freedesktop.UDisks2";
const ROOT: &str = "/org/freedesktop/UDisks2";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
const ATA: &str = "org.freedesktop.UDisks2.Drive.Ata";
const NVME: &str = "org.freedesktop.UDisks2.NVMe.Controller";

struct Bus<'a>(&'a Path);

impl Bus<'_> {
    fn call(
        &self,
        path: &str,
        interface: &str,
        method: &'static str,
        arguments: &[&str],
    ) -> Result<Vec<u8>, Error> {
        let output = Command::new(self.0)
            .args([
                "--system",
                "--json=short",
                "--allow-interactive-authorization=no",
                "--timeout=5s",
                "call",
                SERVICE,
                path,
                interface,
                method,
            ])
            .args(arguments)
            .output()
            .map_err(Error::Io)?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(Error::UDisks(format!(
                "{method}: {} ({})",
                stderr.trim(),
                output.status
            )));
        }
        Ok(output.stdout)
    }

    fn read(
        &self,
        path: &str,
        interface: &str,
        method: &'static str,
        arguments: &[&str],
        signature: &str,
    ) -> Result<Value, Error> {
        let output = self.call(path, interface, method, arguments)?;
        let reply: Value =
            serde_json::from_slice(&output).map_err(|_| Error::InvalidReply(method))?;
        match reply["data"].as_array().map(Vec::as_slice) {
            Some([value]) if reply["type"] == signature => Ok(value.clone()),
            _ => Err(Error::InvalidReply(method)),
        }
    }
}

pub(super) fn read(
    executable: &Path,
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
) -> Result<(), Error> {
    if ctx.stopping() {
        return Ok(());
    }
    let bus = Bus(executable);
    let objects = bus.read(
        ROOT,
        "org.freedesktop.DBus.ObjectManager",
        "GetManagedObjects",
        &[],
        "a{oa{sa{sv}}}",
    )?;
    ctx.progress();
    let objects = objects
        .as_object()
        .ok_or(Error::InvalidReply("GetManagedObjects"))?;
    for (path, interfaces) in objects {
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        let Some(drive) = interfaces.get(DRIVE) else {
            continue;
        };
        let interface = if interfaces.get(NVME).is_some() {
            Some(NVME)
        } else if interfaces.get(ATA).is_some()
            && property(&interfaces[ATA], "SmartSupported").as_bool() == Some(true)
            && property(&interfaces[ATA], "SmartEnabled").as_bool() == Some(true)
        {
            Some(ATA)
        } else {
            None
        };

        let smart = match interface {
            Some(interface) => match readings(&bus, path, interface, ctx, response) {
                Ok(readings) => Some(readings),
                Err(error) => {
                    warn(ctx, response, format!("{path}: {error}"));
                    None
                }
            },
            None => {
                warn(
                    ctx,
                    response,
                    format!("{path}: SMART is unavailable or disabled"),
                );
                None
            }
        };
        response.drives.push(Drive {
            object_path: path.clone(),
            model: property(drive, "Model")
                .as_str()
                .filter(|model| !model.is_empty())
                .map(str::to_owned),
            smart,
        });
    }
    Ok(())
}

fn property<'a>(properties: &'a Value, name: &str) -> &'a Value {
    &properties[name]["data"]
}

fn nonzero(value: &Value) -> Option<u64> {
    value.as_u64().filter(|&number| number != 0)
}

fn readings(
    bus: &Bus<'_>,
    path: &str,
    interface: &str,
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
) -> Result<SmartReadings, Error> {
    let options: &[&str] = if interface == ATA {
        &[
            "a{sv}",
            "2",
            "auth.no_user_interaction",
            "b",
            "true",
            "nowakeup",
            "b",
            "true",
        ]
    } else {
        &["a{sv}", "1", "auth.no_user_interaction", "b", "true"]
    };
    bus.call(path, interface, "SmartUpdate", options)?;
    ctx.progress();
    let properties = bus.read(
        path,
        "org.freedesktop.DBus.Properties",
        "GetAll",
        &["s", interface],
        "a{sv}",
    )?;
    ctx.progress();
    let updated_ms = nonzero(property(&properties, "SmartUpdated"))
        .and_then(|seconds| seconds.checked_mul(1000))
        .ok_or(Error::InvalidReply("GetAll (SmartUpdated)"))?;
    let ata = interface == ATA;
    let mut readings = SmartReadings {
        updated_ms,
        bad_sectors: property(&properties, "SmartNumBadSectors")
            .as_u64()
            .filter(|_| ata),
        media_errors: None,
        wear_percent_used: None,
        temperature_kelvin: property(&properties, "SmartTemperature")
            .as_f64()
            .filter(|&kelvin| kelvin > 0.0),
        power_on_hours: if ata {
            nonzero(property(&properties, "SmartPowerOnSeconds"))
                .map(|seconds| seconds as f64 / 3600.0)
        } else {
            nonzero(property(&properties, "SmartPowerOnHours")).map(|hours| hours as f64)
        },
    };
    if !ctx.stopping() {
        let signature = if ata { "a(ysqiiixia{sv})" } else { "a{sv}" };
        let attributes = bus.read(path, interface, "SmartGetAttributes", options, signature);
        ctx.progress();
        match attributes {
            Ok(attributes) if ata && attributes.is_array() => {
                readings.wear_percent_used = ata_wear(&attributes);
            }
            Ok(attributes) if !ata && attributes.is_object() => {
                readings.wear_percent_used = property(&attributes, "percent_used").as_u64();
                readings.media_errors = property(&attributes, "media_errors").as_u64();
            }
            Ok(_) => warn(ctx, response, format!("{path}: invalid SMART attributes")),
            Err(error) => warn(ctx, response, format!("{path}: {error}")),
        }
    }
    if readings.temperature_kelvin.is_none()
        || readings.power_on_hours.is_none()
        || (ata && readings.bad_sectors.is_none())
    {
        warn(
            ctx,
            response,
            format!("{path}: some SMART readings are unknown"),
        );
    }
    Ok(readings)
}

fn ata_wear(attributes: &Value) -> Option<u64> {
    // Use only attributes that UDisks identifies as normalized endurance remaining.
    attributes
        .as_array()?
        .iter()
        .find_map(|attribute| match attribute[1].as_str()? {
            "media-wearout-indicator" | "ssd-life-left" => {
                100_u64.checked_sub(attribute[3].as_u64()?)
            }
            _ => None,
        })
}
