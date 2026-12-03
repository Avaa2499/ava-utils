//! Gets the weather forecast for a place.
//!
//! One command, [`Request::Forecast`]: a town or coordinates and a number of days in,
//! a [`Response`] (hour-by-hour and day-by-day values) out. It asks the free,
//! account-free Open-Meteo API, only when asked. A town is turned into coordinates with
//! Open-Meteo's geocoding API; the user's own location is never looked up.
//!
//! Units are fixed: temperatures in °C, rain in mm, wind in km/h, probabilities in %.
//! Times are Unix seconds (UTC); the place's offset from UTC is in [`Place`].

use au_core::{Ctx, Level};
use serde::Deserialize;
use std::fmt;
use std::time::Duration;

/// Default of the `forecast_url` setting.
const DEFAULT_FORECAST_URL: &str = "https://api.open-meteo.com";
/// Default of the `geocoding_url` setting.
const DEFAULT_GEOCODING_URL: &str = "https://geocoding-api.open-meteo.com";
/// Default of the `timeout_secs` setting.
const DEFAULT_TIMEOUT_SECS: u64 = 30;
/// The most forecast days Open-Meteo gives.
pub const MAX_DAYS: u64 = 16;

/// Where to get the forecast for.
#[derive(Debug, Clone, PartialEq)]
pub enum Location {
    /// A town name, e.g. "Berlin". The first match from geocoding is used.
    Town(String),
    /// Coordinates in decimal degrees.
    Coordinates {
        /// -90 to 90.
        latitude: f64,
        /// -180 to 180.
        longitude: f64,
    },
}

/// One variant per command in `manifest.toml`.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// `forecast`: the forecast for a place.
    Forecast {
        /// The place.
        location: Location,
        /// Days of forecast, today included: 1 to [`MAX_DAYS`].
        days: u64,
    },
}

/// The place the forecast is for, as the services resolved it.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    /// Town name from geocoding; `None` when coordinates were given.
    pub name: Option<String>,
    /// Country from geocoding, if known.
    pub country: Option<String>,
    /// Latitude the forecast is for.
    pub latitude: f64,
    /// Longitude the forecast is for.
    pub longitude: f64,
    /// IANA time zone of the place, e.g. "Europe/Berlin".
    pub timezone: String,
    /// The place's offset from UTC, seconds.
    pub utc_offset_secs: i64,
}

/// One hour of forecast. A value is `None` when the service has none for that hour.
#[derive(Debug, Clone, PartialEq)]
pub struct Hour {
    /// Start of the hour, Unix seconds.
    pub time: i64,
    /// Air temperature at 2 m, °C.
    pub temperature_c: Option<f64>,
    /// Rain, showers and snow in this hour, mm.
    pub precipitation_mm: Option<f64>,
    /// Chance of precipitation, %.
    pub precipitation_probability_pct: Option<f64>,
    /// WMO weather code (0 clear, 61 rain, 71 snow, 95 thunderstorm, ...).
    pub weather_code: Option<u8>,
    /// Wind speed at 10 m, km/h.
    pub wind_speed_kmh: Option<f64>,
}

/// One day of forecast. A value is `None` when the service has none for that day.
#[derive(Debug, Clone, PartialEq)]
pub struct Day {
    /// Start of the day (midnight at the place), Unix seconds.
    pub date: i64,
    /// Highest temperature, °C.
    pub temperature_max_c: Option<f64>,
    /// Lowest temperature, °C.
    pub temperature_min_c: Option<f64>,
    /// Total precipitation, mm.
    pub precipitation_sum_mm: Option<f64>,
    /// Highest hourly chance of precipitation, %.
    pub precipitation_probability_max_pct: Option<f64>,
    /// Most severe WMO weather code of the day.
    pub weather_code: Option<u8>,
}

/// The forecast for one place.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    /// Where it is for.
    pub place: Place,
    /// Hour by hour, in time order.
    pub hours: Vec<Hour>,
    /// Day by day, in date order.
    pub days: Vec<Day>,
}

/// Why a forecast could not be fetched.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// The town name is empty.
    EmptyTown,
    /// Latitude or longitude is out of range or not a number.
    InvalidCoordinates,
    /// `days` is 0 or more than [`MAX_DAYS`].
    InvalidDays(u64),
    /// A setting has a value that can't be used.
    BadSetting {
        /// The setting's name.
        name: String,
        /// Its value.
        value: String,
    },
    /// Geocoding found no place with this name.
    PlaceNotFound(String),
    /// The service answered with an error status, and its reason if it gave one.
    Status {
        /// HTTP status code.
        code: u16,
        /// The service's `reason` text, or the start of the body.
        reason: String,
    },
    /// The service could not be reached or the connection broke.
    Network(String),
    /// The answer was not the JSON expected.
    BadResponse(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyTown => write!(f, "town name is empty"),
            Self::InvalidCoordinates => write!(f, "coordinates out of range"),
            Self::InvalidDays(d) => write!(f, "days must be 1 to {MAX_DAYS}, got {d}"),
            Self::BadSetting { name, value } => {
                write!(f, "setting {name} has a bad value: {value:?}")
            }
            Self::PlaceNotFound(t) => write!(f, "no place found named {t:?}"),
            Self::Status { code, reason } => write!(f, "service answered HTTP {code}: {reason}"),
            Self::Network(e) => write!(f, "could not reach the service: {e}"),
            Self::BadResponse(e) => write!(f, "unexpected answer from the service: {e}"),
        }
    }
}

impl std::error::Error for Error {}

/// The crate's one door.
pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    match request {
        Request::Forecast { location, days } => forecast(&location, days, ctx),
    }
}

/// Makes one geocoding request for a town, then one forecast request.
fn forecast(
    location: &Location,
    days: u64,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    if days == 0 || days > MAX_DAYS {
        return Err(Error::InvalidDays(days));
    }
    let forecast_url = ctx
        .setting("forecast_url")
        .unwrap_or_else(|| DEFAULT_FORECAST_URL.into());
    let geocoding_url = ctx
        .setting("geocoding_url")
        .unwrap_or_else(|| DEFAULT_GEOCODING_URL.into());
    let timeout_secs = match ctx.setting("timeout_secs") {
        None => DEFAULT_TIMEOUT_SECS,
        Some(v) => match v.trim().parse::<u64>() {
            Ok(n) if n > 0 => n,
            _ => {
                return Err(Error::BadSetting {
                    name: "timeout_secs".into(),
                    value: v,
                });
            }
        },
    };
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .build()
        .new_agent();

    let (name, country, latitude, longitude) = match location {
        Location::Coordinates {
            latitude,
            longitude,
        } => {
            check_coordinates(*latitude, *longitude)?;
            (None, None, *latitude, *longitude)
        }
        Location::Town(town) => {
            let town = town.trim();
            if town.is_empty() {
                return Err(Error::EmptyTown);
            }
            let hit = geocode(&agent, &geocoding_url, town)?;
            ctx.log(
                Level::Info,
                &format!(
                    "{town:?} is {} at {}, {}",
                    hit.name, hit.latitude, hit.longitude
                ),
            );
            ctx.progress();
            (Some(hit.name), hit.country, hit.latitude, hit.longitude)
        }
    };

    let url = format!(
        "{}/v1/forecast?latitude={latitude}&longitude={longitude}\
         &hourly=temperature_2m,precipitation,precipitation_probability,weather_code,wind_speed_10m\
         &daily=temperature_2m_max,temperature_2m_min,precipitation_sum,precipitation_probability_max,weather_code\
         &timezone=auto&timeformat=unixtime&forecast_days={days}",
        forecast_url.trim_end_matches('/'),
    );
    let raw: RawForecast = get_json(&agent, &url)?;
    ctx.progress();
    let response = Response {
        place: Place {
            name,
            country,
            latitude: raw.latitude,
            longitude: raw.longitude,
            timezone: raw.timezone,
            utc_offset_secs: raw.utc_offset_seconds,
        },
        hours: raw.hourly.map(RawHourly::into_hours).unwrap_or_default(),
        days: raw.daily.map(RawDaily::into_days).unwrap_or_default(),
    };
    ctx.log(
        Level::Info,
        &format!(
            "forecast for {}, {}: {} hours, {} days",
            response.place.latitude,
            response.place.longitude,
            response.hours.len(),
            response.days.len()
        ),
    );
    Ok(response)
}

fn check_coordinates(lat: f64, lon: f64) -> Result<(), Error> {
    if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
        Ok(())
    } else {
        Err(Error::InvalidCoordinates)
    }
}

fn geocode(agent: &ureq::Agent, base: &str, town: &str) -> Result<GeoHit, Error> {
    let url = format!(
        "{}/v1/search?name={}&count=1&format=json",
        base.trim_end_matches('/'),
        encode_query(town)
    );
    let raw: RawGeocoding = get_json(agent, &url)?;
    raw.results
        .and_then(|r| r.into_iter().next())
        .ok_or_else(|| Error::PlaceNotFound(town.to_string()))
}

fn get_json<T: for<'de> Deserialize<'de>>(agent: &ureq::Agent, url: &str) -> Result<T, Error> {
    let mut response = agent
        .get(url)
        .call()
        .map_err(|e| Error::Network(e.to_string()))?;
    let code = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|e| Error::Network(e.to_string()))?;
    if !(200..300).contains(&code) {
        let reason = serde_json::from_str::<RawError>(&body)
            .ok()
            .and_then(|e| e.reason)
            .unwrap_or_else(|| body.chars().take(200).collect());
        return Err(Error::Status { code, reason });
    }
    serde_json::from_str(&body).map_err(|e| Error::BadResponse(e.to_string()))
}

/// Percent-encodes everything except unreserved characters (RFC 3986).
fn encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Deserialize)]
struct RawError {
    reason: Option<String>,
}

#[derive(Deserialize)]
struct RawGeocoding {
    results: Option<Vec<GeoHit>>,
}

#[derive(Deserialize)]
struct GeoHit {
    name: String,
    country: Option<String>,
    latitude: f64,
    longitude: f64,
}

#[derive(Deserialize)]
struct RawForecast {
    latitude: f64,
    longitude: f64,
    timezone: String,
    #[serde(default)]
    utc_offset_seconds: i64,
    hourly: Option<RawHourly>,
    daily: Option<RawDaily>,
}

#[derive(Deserialize)]
struct RawHourly {
    time: Vec<i64>,
    #[serde(default)]
    temperature_2m: Vec<Option<f64>>,
    #[serde(default)]
    precipitation: Vec<Option<f64>>,
    #[serde(default)]
    precipitation_probability: Vec<Option<f64>>,
    #[serde(default)]
    weather_code: Vec<Option<f64>>,
    #[serde(default)]
    wind_speed_10m: Vec<Option<f64>>,
}

#[derive(Deserialize)]
struct RawDaily {
    time: Vec<i64>,
    #[serde(default)]
    temperature_2m_max: Vec<Option<f64>>,
    #[serde(default)]
    temperature_2m_min: Vec<Option<f64>>,
    #[serde(default)]
    precipitation_sum: Vec<Option<f64>>,
    #[serde(default)]
    precipitation_probability_max: Vec<Option<f64>>,
    #[serde(default)]
    weather_code: Vec<Option<f64>>,
}

/// The value at `i`, or `None` if the list is shorter or the value is null.
fn at(v: &[Option<f64>], i: usize) -> Option<f64> {
    v.get(i).copied().flatten()
}

fn code_at(v: &[Option<f64>], i: usize) -> Option<u8> {
    at(v, i)
        .filter(|c| (0.0..=255.0).contains(c))
        .map(|c| c as u8)
}

impl RawHourly {
    fn into_hours(self) -> Vec<Hour> {
        let Self {
            time,
            temperature_2m,
            precipitation,
            precipitation_probability,
            weather_code,
            wind_speed_10m,
        } = self;
        time.into_iter()
            .enumerate()
            .map(|(i, time)| Hour {
                time,
                temperature_c: at(&temperature_2m, i),
                precipitation_mm: at(&precipitation, i),
                precipitation_probability_pct: at(&precipitation_probability, i),
                weather_code: code_at(&weather_code, i),
                wind_speed_kmh: at(&wind_speed_10m, i),
            })
            .collect()
    }
}

impl RawDaily {
    fn into_days(self) -> Vec<Day> {
        let Self {
            time,
            temperature_2m_max,
            temperature_2m_min,
            precipitation_sum,
            precipitation_probability_max,
            weather_code,
        } = self;
        time.into_iter()
            .enumerate()
            .map(|(i, date)| Day {
                date,
                temperature_max_c: at(&temperature_2m_max, i),
                temperature_min_c: at(&temperature_2m_min, i),
                precipitation_sum_mm: at(&precipitation_sum, i),
                precipitation_probability_max_pct: at(&precipitation_probability_max, i),
                weather_code: code_at(&weather_code, i),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
