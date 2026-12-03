use super::{Ctx, Response, Sensor, fs, invalid, io, read as read_file, warn};
use std::path::Path;

pub(super) fn read(folder: &Path, ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    if ctx.stopping() {
        return;
    }
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => {
            warn(ctx, response, folder, error);
            return;
        }
    };
    for entry in entries {
        if ctx.stopping() {
            return;
        }
        ctx.progress();
        match entry {
            Ok(entry) => {
                let name = entry.file_name();
                if name
                    .to_str()
                    .and_then(|name| name.strip_prefix("hwmon"))
                    .is_some_and(is_index)
                {
                    read_chip(&entry.path(), &name.to_string_lossy(), ctx, response);
                }
            }
            Err(error) => warn(ctx, response, folder, error),
        }
    }
}

fn is_index(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn read_chip(folder: &Path, fallback: &str, ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => {
            warn(ctx, response, folder, error);
            return;
        }
    };
    let chip = read_file(&folder.join("name"), ctx, response, |text| {
        let name = text.trim();
        if name.is_empty() {
            return Err(invalid("empty hwmon name"));
        }
        Ok(name.to_owned())
    })
    .unwrap_or_else(|| fallback.into());
    for entry in entries {
        if ctx.stopping() {
            return;
        }
        ctx.progress();
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warn(ctx, response, folder, error);
                continue;
            }
        };
        let name = entry.file_name();
        let Some(channel) = name.to_str().and_then(|name| name.strip_suffix("_input")) else {
            continue;
        };
        let temperature = channel.strip_prefix("temp").is_some_and(is_index);
        if !temperature && !channel.strip_prefix("fan").is_some_and(is_index) {
            continue;
        }
        let path = entry.path();
        let Some(value) = read_file(&path, ctx, response, |text| {
            let value = text
                .trim()
                .parse::<i64>()
                .map_err(|_| invalid("invalid sensor value"))?;
            if !temperature && value < 0 {
                return Err(invalid("negative fan speed"));
            }
            Ok(value)
        }) else {
            continue;
        };
        let label_path = folder.join(format!("{channel}_label"));
        let label = read_label(&label_path, ctx, response);
        let sensor = Sensor {
            chip: chip.clone(),
            path,
            label,
            value,
        };
        if temperature {
            response.temperatures.push(sensor);
        } else {
            response.fan_speeds.push(sensor);
        }
    }
}

fn read_label(path: &Path, ctx: &mut dyn Ctx<Response>, response: &mut Response) -> Option<String> {
    if ctx.stopping() {
        return None;
    }
    let result = fs::read_to_string(path);
    ctx.progress();
    match result {
        Ok(text) if !text.trim().is_empty() => Some(text.trim().into()),
        Ok(_) => {
            warn(ctx, response, path, "empty sensor label");
            None
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            warn(ctx, response, path, error);
            None
        }
    }
}
