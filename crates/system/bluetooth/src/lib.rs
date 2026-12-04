//! Read devices and connection events from BlueZ over D-Bus.

use async_io::Timer;
use au_core::{Ctx, Level};
use futures_lite::{StreamExt, future};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io;
use std::time::Duration;
use zbus::fdo::{DBusProxy, ManagedObjects};
use zbus::message::Type;
use zbus::names::BusName;
use zbus::zvariant::OwnedValue;
use zbus::{Connection, MatchRule, MessageStream, connection::Builder};

#[cfg(test)]
mod fake_bluez;

#[cfg(test)]
mod tests;

const BLUEZ: &str = "org.bluez";
const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";
const DEFAULT_BUS: &str = "unix:path=/run/dbus/system_bus_socket";
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
const STOP_INTERVAL: Duration = Duration::from_millis(100);
const TEMP_MAX_AGE: Duration = Duration::from_secs(3600);
type Properties = HashMap<String, OwnedValue>;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    List,
    Watch,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub path: String,
    pub address: String,
    pub name: Option<String>,
    pub paired: bool,
    pub connected: bool,
    pub battery_percent: Option<u8>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Listed {
        devices: Vec<Device>,
        warnings: Vec<String>,
    },
    ConnectionChanged(Device),
    Stopped {
        warnings: Vec<String>,
    },
}

#[derive(Debug)]
pub enum Error {
    InvalidBusAddress(zbus::Error),
    Bluez(zbus::Error),
    BusTimeout,
    SignalStreamEnded,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBusAddress(error) => write!(f, "invalid setting bus_address: {error}"),
            Self::Bluez(error) => write!(f, "BlueZ D-Bus error: {error}"),
            Self::BusTimeout => f.write_str("timed out connecting to the BlueZ message bus"),
            Self::SignalStreamEnded => f.write_str("BlueZ signal stream ended"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidBusAddress(error) | Self::Bluez(error) => Some(error),
            _ => None,
        }
    }
}

impl From<zbus::Error> for Error {
    fn from(error: zbus::Error) -> Self {
        Self::Bluez(error)
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let mut warnings = Vec::new();
    clean_temps(ctx, &mut warnings);
    let address = ctx
        .setting("bus_address")
        .unwrap_or_else(|| DEFAULT_BUS.into());
    let builder = Builder::address(address.as_str()).map_err(Error::InvalidBusAddress)?;
    if request == Request::Watch && ctx.stopping() {
        return Ok(Response::Stopped { warnings });
    }

    future::block_on(async {
        let connection = future::race(
            async { Ok(builder.method_timeout(CALL_TIMEOUT).build().await?) },
            async {
                Timer::after(CALL_TIMEOUT).await;
                Err(Error::BusTimeout)
            },
        )
        .await?;
        match request {
            Request::List => list(&connection, ctx, warnings).await,
            Request::Watch => watch(&connection, ctx, warnings).await,
        }
    })
}

async fn snapshot(connection: &Connection, destination: &str) -> Result<ManagedObjects, Error> {
    let reply = connection
        .call_method(
            Some(destination),
            "/",
            Some("org.freedesktop.DBus.ObjectManager"),
            "GetManagedObjects",
            &(),
        )
        .await?;
    Ok(reply.body().deserialize()?)
}

async fn list(
    connection: &Connection,
    ctx: &mut dyn Ctx<Response>,
    mut warnings: Vec<String>,
) -> Result<Response, Error> {
    let mut devices = Vec::new();
    for (path, interfaces) in snapshot(connection, BLUEZ).await? {
        let Some(properties) = interfaces.get(DEVICE) else {
            continue;
        };
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        if let Some(device) = read_device(
            path.as_str(),
            properties,
            interfaces.get(BATTERY),
            None,
            ctx,
            &mut warnings,
        ) {
            devices.push(device);
        }
    }
    devices.sort_by(|a, b| a.path.cmp(&b.path));
    warnings.sort();
    Ok(Response::Listed { devices, warnings })
}

async fn watch(
    connection: &Connection,
    ctx: &mut dyn Ctx<Response>,
    mut warnings: Vec<String>,
) -> Result<Response, Error> {
    let bus = DBusProxy::new(connection).await?;
    let owner = bus
        .get_name_owner(BusName::try_from(BLUEZ).map_err(zbus::Error::from)?)
        .await
        .map_err(zbus::Error::from)?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(owner.as_str())?
        .path_namespace("/org/bluez")?
        .interface("org.freedesktop.DBus.Properties")?
        .member("PropertiesChanged")?
        .build();
    let mut signals = MessageStream::for_match_rule(rule, connection, None).await?;
    // Stop with an error if this BlueZ instance disappears. A new watch resolves its new owner.
    let owner_rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .arg(0, BLUEZ)?
        .build();
    let mut owners = MessageStream::for_match_rule(owner_rule, connection, None).await?;
    if bus
        .get_name_owner(BusName::try_from(BLUEZ).map_err(zbus::Error::from)?)
        .await
        .map_err(zbus::Error::from)?
        != owner
    {
        return Err(Error::SignalStreamEnded);
    }
    ctx.log(Level::Info, "Watching BlueZ connection changes");

    while !ctx.stopping() {
        // The timer checks cancellation only. Device reads happen in response to a signal.
        let signal = future::race(
            async {
                signals
                    .next()
                    .await
                    .ok_or(Error::SignalStreamEnded)?
                    .map(Some)
                    .map_err(Error::from)
            },
            future::race(
                async {
                    owners.next().await.ok_or(Error::SignalStreamEnded)??;
                    Err(Error::SignalStreamEnded)
                },
                async {
                    Timer::after(STOP_INTERVAL).await;
                    Ok(None)
                },
            ),
        )
        .await?;
        let Some(signal) = signal else { continue };
        let header = signal.header();
        let Some(path) = header.path() else { continue };
        let (interface, changed, invalidated): (String, Properties, Vec<String>) =
            match signal.body().deserialize() {
                Ok(body) => body,
                Err(error) => {
                    warn(
                        ctx,
                        &mut warnings,
                        format!("{path}: unreadable signal: {error}"),
                    );
                    continue;
                }
            };
        if interface != DEVICE {
            continue;
        }
        let connected = match changed.get("Connected").map(bool::try_from) {
            Some(Ok(connected)) => Some(connected),
            Some(Err(_)) => {
                warn(
                    ctx,
                    &mut warnings,
                    format!("{path}: invalid Connected signal value"),
                );
                continue;
            }
            None if invalidated.iter().any(|name| name == "Connected") => None,
            None => continue,
        };

        ctx.progress();
        let objects = snapshot(connection, owner.as_str()).await?;
        let Some(interfaces) = objects.get(path) else {
            warn(
                ctx,
                &mut warnings,
                format!("{path}: device disappeared before it could be read"),
            );
            continue;
        };
        let Some(properties) = interfaces.get(DEVICE) else {
            warn(
                ctx,
                &mut warnings,
                format!("{path}: missing device interface"),
            );
            continue;
        };
        if let Some(device) = read_device(
            path.as_str(),
            properties,
            interfaces.get(BATTERY),
            connected,
            ctx,
            &mut warnings,
        ) {
            ctx.emit(Response::ConnectionChanged(device));
        }
    }
    Ok(Response::Stopped { warnings })
}

fn read_device(
    path: &str,
    properties: &Properties,
    battery: Option<&Properties>,
    connected: Option<bool>,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) -> Option<Device> {
    let (Some(address), Some(paired), Some(connected)) = (
        property::<&str>(properties, "Address").filter(|address| !address.is_empty()),
        property(properties, "Paired"),
        connected.or_else(|| property(properties, "Connected")),
    ) else {
        warn(
            ctx,
            warnings,
            format!("{path}: missing or invalid Address, Paired or Connected"),
        );
        return None;
    };
    let name = property::<&str>(properties, "Alias").or_else(|| property(properties, "Name"));
    let battery_percent = battery.and_then(|properties| {
        let percent = property::<u8>(properties, "Percentage").filter(|percent| *percent <= 100);
        if percent.is_none() {
            warn(
                ctx,
                warnings,
                format!("{path}: missing or invalid battery percentage"),
            );
        }
        percent
    });

    Some(Device {
        path: path.into(),
        address: address.into(),
        name: name.map(str::to_owned),
        paired,
        connected,
        battery_percent,
    })
}

fn property<'a, T: TryFrom<&'a OwnedValue>>(properties: &'a Properties, name: &str) -> Option<T> {
    properties
        .get(name)
        .and_then(|value| T::try_from(value).ok())
}

fn warn(ctx: &mut dyn Ctx<Response>, warnings: &mut Vec<String>, message: String) {
    ctx.log(Level::Yellow, &message);
    if !warnings.contains(&message) {
        warnings.push(message);
    }
}

fn clean_temps(ctx: &mut dyn Ctx<Response>, warnings: &mut Vec<String>) {
    let remove_old = |entry: io::Result<fs::DirEntry>| -> io::Result<Option<fs::DirEntry>> {
        let entry = entry?;
        let name = entry.file_name();
        let is_temp = name.to_str().is_some_and(|name| {
            name.strip_prefix('.')
                .and_then(|name| name.rsplit_once(".tmp-"))
                .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty())
        });
        if !is_temp || !entry.file_type()?.is_file() {
            return Ok(None);
        }
        let age = entry.metadata()?.modified()?.elapsed().unwrap_or_default();
        if age <= TEMP_MAX_AGE {
            return Ok(None);
        }
        fs::remove_file(entry.path())?;
        Ok(Some(entry))
    };

    let entries = match fs::read_dir(ctx.data_dir()) {
        Ok(entries) => entries,
        Err(error) => {
            warn(
                ctx,
                warnings,
                format!("Cannot read Bluetooth data folder: {error}"),
            );
            return;
        }
    };
    for result in entries.map(remove_old) {
        match result {
            Ok(Some(entry)) => {
                ctx.log(
                    Level::Info,
                    &format!("Removed old temp file {:?}", entry.file_name()),
                );
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => warn(
                ctx,
                warnings,
                format!("Cannot clean Bluetooth temp file: {error}"),
            ),
            Ok(None) => {}
        }
    }
}
