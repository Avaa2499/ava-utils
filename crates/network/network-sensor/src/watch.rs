use au_core::{Ctx, Level};
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use crate::{Error, Link, LinkKind, Response};

struct Settings {
    nmcli: PathBuf,
    iw: PathBuf,
    sys_net: PathBuf,
}

impl Settings {
    fn read(ctx: &dyn Ctx<Response>) -> Result<Self, Error> {
        let path = |name, default: &str| {
            let value = PathBuf::from(ctx.setting(name).unwrap_or_else(|| default.into()));
            if value.is_absolute() && !value.as_os_str().as_encoded_bytes().contains(&0) {
                Ok(value)
            } else {
                Err(Error::Setting(name))
            }
        };
        Ok(Self {
            nmcli: path("nmcli_path", "/usr/bin/nmcli")?,
            iw: path("iw_path", "/usr/bin/iw")?,
            sys_net: path("sys_net_path", "/sys/class/net")?,
        })
    }

    fn nmcli(&self) -> Command {
        let mut command = Command::new(&self.nmcli);
        command.env("LC_ALL", "C").args(["--colors", "no"]);
        command
    }

    fn query(&self, args: &[&str]) -> Result<String, Error> {
        let output = self.nmcli().args(args).output()?;
        if !output.status.success() {
            return Err(Error::NetworkManager(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        String::from_utf8(output.stdout).map_err(|error| Error::NetworkManager(error.to_string()))
    }

    fn snapshot(&self, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
        let connectivity = self.query(&["networking", "connectivity"])?;
        ctx.progress();
        let online = match connectivity.trim() {
            "full" => Some(true),
            "none" | "portal" | "limited" => Some(false),
            "unknown" => None,
            value => {
                return Err(Error::NetworkManager(format!(
                    "Unknown connectivity {value:?}"
                )));
            }
        };
        let devices = self.query(&[
            "-t",
            "-e",
            "no",
            "-f",
            "DEVICE,TYPE,STATE",
            "device",
            "status",
        ])?;
        let mut links = Vec::new();
        let mut warnings = Vec::new();
        for line in devices.lines() {
            if ctx.stopping() {
                return Ok(Response::Stopped);
            }
            ctx.progress();
            let Some((interface, kind, state)) = device(line) else {
                warn(
                    ctx,
                    &mut warnings,
                    format!("Unreadable device row {line:?}"),
                );
                continue;
            };
            if !matches!(state, "connected" | "connected (externally)") {
                continue;
            }
            let kind = match kind {
                "ethernet" => LinkKind::Wired,
                "wifi" => LinkKind::WiFi,
                _ => continue,
            };
            let bits_per_second = self.link_speed(interface, kind);
            if bits_per_second.is_none() {
                warn(
                    ctx,
                    &mut warnings,
                    format!("Link speed unavailable for {interface}"),
                );
            }
            links.push(Link {
                interface: interface.into(),
                kind,
                bits_per_second,
            });
        }
        links.sort();
        warnings.sort();
        Ok(Response::State {
            online,
            links,
            warnings,
        })
    }

    fn link_speed(&self, interface: &str, kind: LinkKind) -> Option<u64> {
        match kind {
            LinkKind::Wired => {
                let speed = fs::read_to_string(self.sys_net.join(interface).join("speed")).ok()?;
                speed.trim().parse::<u64>().ok()?.checked_mul(1_000_000)
            }
            LinkKind::WiFi => {
                let output = Command::new(&self.iw)
                    .env("LC_ALL", "C")
                    .args(["dev", interface, "link"])
                    .output()
                    .ok()?;
                if !output.status.success() {
                    return None;
                }
                let text = String::from_utf8(output.stdout).ok()?;
                let bitrate = text
                    .lines()
                    .find_map(|line| line.trim().strip_prefix("tx bitrate:"))?;
                let mut fields = bitrate.split_whitespace();
                let speed = fields.next()?;
                if fields.next()? != "MBit/s" {
                    return None;
                }
                let (whole, fraction) = speed.split_once('.').unwrap_or((speed, "0"));
                if fraction.len() > 6 || fraction.is_empty() {
                    return None;
                }
                let fraction_bits =
                    fraction.parse::<u64>().ok()? * 10_u64.pow(6 - fraction.len() as u32);
                whole
                    .parse::<u64>()
                    .ok()?
                    .checked_mul(1_000_000)?
                    .checked_add(fraction_bits)
            }
        }
    }
}

fn device(line: &str) -> Option<(&str, &str, &str)> {
    let (device_and_kind, state) = line.rsplit_once(':')?;
    let (interface, kind) = device_and_kind.rsplit_once(':')?;
    if interface.is_empty() || matches!(interface, "." | "..") || interface.contains('/') {
        return None;
    }
    Some((interface, kind, state))
}

fn warn(ctx: &mut dyn Ctx<Response>, warnings: &mut Vec<String>, message: String) {
    ctx.log(Level::Yellow, &message);
    warnings.push(message);
}

struct Monitor(Child);

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) fn run(ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let settings = Settings::read(ctx)?;
    let mut monitor = Monitor(
        settings
            .nmcli()
            .arg("monitor")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let stdout = monitor
        .0
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("Missing monitor output"))?;
    let (send, receive) = mpsc::sync_channel(1);
    let reader = thread::Builder::new().spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let failed = line.is_err();
            if send.send(line).is_err() || failed {
                break;
            }
        }
    })?;

    let result = (|| {
        let mut last = None;
        while !ctx.stopping() {
            let state = settings.snapshot(ctx)?;
            if ctx.stopping() {
                break;
            }
            if last.as_ref() != Some(&state) {
                last = Some(state.clone());
                ctx.emit(state);
            }
            while !ctx.stopping() {
                match receive.recv_timeout(Duration::from_millis(100)) {
                    Ok(event) => {
                        event?;
                        ctx.progress();
                        break;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(Error::NetworkManager("Event monitor exited".into()));
                    }
                }
            }
        }
        Ok(Response::Stopped)
    })();
    drop(receive);
    drop(monitor);
    reader
        .join()
        .map_err(|_| io::Error::other("Event reader failed"))?;
    result
}
