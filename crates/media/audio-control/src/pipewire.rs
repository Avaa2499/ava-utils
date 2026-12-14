use super::{Active, Device, Error, Response, State, check_stopping, setting};
use au_core::Ctx;
use serde_json::Value;
use std::io::Read;
use std::process::{Command, Stdio};

const SINK: &str = "Audio/Sink";
const SOURCE: &str = "Audio/Source";

pub(super) struct Tools {
    wpctl: String,
    pw_dump: String,
}

struct Dump {
    outputs: Vec<Device>,
    inputs: Vec<Device>,
    default_output: Option<String>,
    default_input: Option<String>,
}

impl Tools {
    pub(super) fn from_settings(ctx: &dyn Ctx<Response>) -> Result<Self, Error> {
        let executable = |name: &'static str, default: &str| {
            let value = setting(ctx, name, default);
            if value.is_empty() || value.contains('\0') {
                return Err(Error::InvalidSetting { name, value });
            }
            Ok(value)
        };
        Ok(Self {
            wpctl: executable("wpctl", "wpctl")?,
            pw_dump: executable("pw_dump", "pw-dump")?,
        })
    }

    pub(super) fn state(&self, ctx: &mut dyn Ctx<Response>) -> Result<State, Error> {
        let dump = self.dump(ctx)?;
        let mut active = |devices: &[Device], default: &Option<String>| {
            let Some(device) = devices
                .iter()
                .find(|device| Some(&device.name) == default.as_ref())
            else {
                return Ok(None);
            };
            let (volume_percent, muted) = self.volume(&device.id.to_string(), ctx)?;
            Ok::<_, Error>(Some(Active {
                device: device.clone(),
                volume_percent,
                muted,
            }))
        };
        let output = active(&dump.outputs, &dump.default_output)?;
        let input = active(&dump.inputs, &dump.default_input)?;
        Ok(State {
            output,
            input,
            outputs: dump.outputs,
            inputs: dump.inputs,
        })
    }

    pub(super) fn set_volume(&self, percent: u8, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
        let level = format!("{percent}%");
        self.wpctl(&["set-volume", "@DEFAULT_AUDIO_SINK@", &level], ctx)
            .map(drop)
    }

    pub(super) fn set_mute(
        &self,
        target: &str,
        muted: bool,
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<(), Error> {
        let flag = if muted { "1" } else { "0" };
        self.wpctl(&["set-mute", target, flag], ctx).map(drop)
    }

    pub(super) fn switch(
        &self,
        output: bool,
        query: &str,
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<Device, Error> {
        let dump = self.dump(ctx)?;
        let devices = if output { &dump.outputs } else { &dump.inputs };
        let device = resolve(devices, query)?.clone();
        self.wpctl(&["set-default", &device.id.to_string()], ctx)?;
        Ok(device)
    }

    fn volume(&self, target: &str, ctx: &mut dyn Ctx<Response>) -> Result<(u32, bool), Error> {
        let bytes = self.wpctl(&["get-volume", target], ctx)?;
        let text = String::from_utf8_lossy(&bytes);
        let bad = |reason: &str| Error::BadOutput {
            tool: self.wpctl.clone(),
            reason: format!("{reason}: {:?}", text.trim()),
        };
        let mut words = text.split_whitespace();
        if words.next() != Some("Volume:") {
            return Err(bad("no volume"));
        }
        let level: f64 = words
            .next()
            .and_then(|word| word.parse().ok())
            .filter(|level: &f64| level.is_finite() && (0.0..=1000.0).contains(level))
            .ok_or_else(|| bad("bad volume"))?;
        let muted = words.any(|word| word == "[MUTED]");
        Ok(((level * 100.0).round() as u32, muted))
    }

    fn dump(&self, ctx: &mut dyn Ctx<Response>) -> Result<Dump, Error> {
        let bytes = capture(&self.pw_dump, &[], ctx)?;
        let bad = |reason: &str| Error::BadOutput {
            tool: self.pw_dump.clone(),
            reason: reason.into(),
        };
        let objects: Value = serde_json::from_slice(&bytes).map_err(|e| bad(&e.to_string()))?;
        let objects = objects.as_array().ok_or_else(|| bad("not a list"))?;
        let mut dump = Dump {
            outputs: Vec::new(),
            inputs: Vec::new(),
            default_output: None,
            default_input: None,
        };
        for object in objects {
            ctx.progress();
            match object["type"].as_str() {
                Some("PipeWire:Interface:Node") => {
                    let props = &object["info"]["props"];
                    let list = match props["media.class"].as_str() {
                        Some(SINK) => &mut dump.outputs,
                        Some(SOURCE) => &mut dump.inputs,
                        _ => continue,
                    };
                    let (Some(id), Some(name)) =
                        (object["id"].as_u64(), props["node.name"].as_str())
                    else {
                        continue;
                    };
                    let id = u32::try_from(id).map_err(|_| bad("node id too large"))?;
                    let description = ["node.description", "node.nick"]
                        .iter()
                        .find_map(|key| props[*key].as_str())
                        .unwrap_or(name);
                    list.push(Device {
                        id,
                        name: name.into(),
                        description: description.into(),
                    });
                }
                Some("PipeWire:Interface:Metadata")
                    if object["props"]["metadata.name"].as_str() == Some("default") =>
                {
                    for entry in object["metadata"].as_array().into_iter().flatten() {
                        let name = entry["value"]["name"].as_str().map(String::from);
                        match entry["key"].as_str() {
                            Some("default.audio.sink") => dump.default_output = name,
                            Some("default.audio.source") => dump.default_input = name,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(dump)
    }

    fn wpctl(&self, args: &[&str], ctx: &mut dyn Ctx<Response>) -> Result<Vec<u8>, Error> {
        capture(&self.wpctl, args, ctx)
    }
}

fn resolve<'a>(devices: &'a [Device], query: &str) -> Result<&'a Device, Error> {
    let query = query.trim();
    if query.is_empty() {
        return Err(Error::NoDevice(String::new()));
    }
    if let Ok(id) = query.parse::<u32>()
        && let Some(device) = devices.iter().find(|device| device.id == id)
    {
        return Ok(device);
    }
    if let Some(device) = devices.iter().find(|device| device.name == query) {
        return Ok(device);
    }
    let lower = query.to_lowercase();
    let mut found = devices.iter().filter(|device| {
        device.name.to_lowercase().contains(&lower)
            || device.description.to_lowercase().contains(&lower)
    });
    match (found.next(), found.next()) {
        (Some(device), None) => Ok(device),
        (None, _) => Err(Error::NoDevice(query.into())),
        (Some(first), Some(second)) => Err(Error::AmbiguousDevice {
            query: query.into(),
            matches: [first, second]
                .into_iter()
                .chain(found)
                .map(|device| device.name.clone())
                .collect(),
        }),
    }
}

fn capture(program: &str, args: &[&str], ctx: &mut dyn Ctx<Response>) -> Result<Vec<u8>, Error> {
    check_stopping(ctx)?;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| Error::ToolMissing {
            tool: program.into(),
            error,
        })?;
    let result = (|| {
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("missing output pipe"))?;
        let mut bytes = Vec::new();
        let mut buffer = [0; 64 * 1024];
        loop {
            check_stopping(ctx)?;
            let size = stdout.read(&mut buffer)?;
            if size == 0 {
                break;
            }
            bytes.extend_from_slice(&buffer[..size]);
            ctx.progress();
        }
        Ok(bytes)
    })();
    if matches!(&result, Err(Error::Stopped)) {
        let _ = child.kill();
    }
    let status = child.wait()?;
    ctx.progress();
    if !status.success() && !matches!(&result, Err(Error::Stopped)) {
        return Err(Error::ToolFailed {
            tool: program.into(),
            status,
        });
    }
    result
}
