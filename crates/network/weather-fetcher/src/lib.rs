//! Fetch an hourly forecast for an explicitly supplied place.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::fmt;
use std::io::{self, Read};
use std::time::Duration;
use ureq::{Agent, http::Uri};

mod jobs;
#[cfg(test)]
mod tests;

#[derive(Debug)]
pub enum Request {
    /// A town (optionally qualified by country) or a latitude,longitude pair.
    Forecast { place: String, days: Option<u64> },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub place: String,
    pub latitude: f64,
    pub longitude: f64,
    pub hourly: Vec<Hour>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Hour {
    pub time_ms: i64,
    pub temperature_c: Option<f64>,
    pub rain_mm: Option<f64>,
    pub precipitation_probability_percent: Option<u64>,
    pub weather_code: Option<u64>,
}

#[derive(Debug)]
pub enum Error {
    InvalidPlace(String),
    InvalidDays(u64),
    InvalidSetting { name: &'static str, value: String },
    TownNotFound(String),
    Stopped,
    InterruptedJob,
    Http(Box<ureq::Error>),
    Io(io::Error),
    Json(serde_json::Error),
    InvalidReply(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPlace(place) => write!(f, "invalid place {place:?}"),
            Self::InvalidDays(days) => write!(f, "forecast days must be 1 to 16, got {days}"),
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::TownNotFound(town) => write!(f, "no match for town {town:?}"),
            Self::Stopped => f.write_str("forecast job stopped"),
            Self::InterruptedJob => {
                f.write_str("forecast job was interrupted before its reply was saved")
            }
            Self::Http(error) => write!(f, "weather request failed: {error}"),
            Self::Io(error) => error.fmt(f),
            Self::Json(error) => error.fmt(f),
            Self::InvalidReply(reason) => write!(f, "invalid weather service reply: {reason}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Http(error) => Some(error.as_ref()),
            Self::Io(error) => Some(error),
            Self::Json(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

fn setting<T>(
    ctx: &dyn Ctx<Response>,
    name: &'static str,
    default: &str,
    parse: impl FnOnce(&str) -> Option<T>,
) -> Result<T, Error> {
    let value = ctx.setting(name).unwrap_or_else(|| default.into());
    parse(&value).ok_or(Error::InvalidSetting { name, value })
}

fn endpoint(base: &str, path: &str) -> Option<Uri> {
    let uri = base.parse::<Uri>().ok()?;
    if !matches!(uri.scheme_str(), Some("https" | "http"))
        || uri.host().is_none_or(str::is_empty)
        || uri.authority()?.as_str().contains('@')
        || base.contains(['?', '#'])
    {
        return None;
    }
    format!("{}{path}", base.trim_end_matches('/')).parse().ok()
}

fn check_stopping(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    Ok(())
}

fn download<T: DeserializeOwned>(
    agent: &Agent,
    url: Uri,
    params: &[(&str, &str)],
    ctx: &mut dyn Ctx<Response>,
) -> Result<T, Error> {
    const MAX_BYTES: usize = 1024 * 1024;
    check_stopping(ctx)?;
    let response = agent
        .get(url)
        .query_pairs(params.iter().copied())
        .call()
        .map_err(|error| Error::Http(Box::new(error)))?;
    if !response.status().is_success() {
        return Err(Error::Http(Box::new(ureq::Error::StatusCode(
            response.status().as_u16(),
        ))));
    }
    ctx.progress();

    let mut reader = response.into_body().into_reader();
    let mut body = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        check_stopping(ctx)?;
        let count = reader.read(&mut chunk)?;
        if count == 0 {
            break;
        }
        if body.len() + count > MAX_BYTES {
            return Err(Error::InvalidReply("response exceeds 1 MiB"));
        }
        body.extend_from_slice(&chunk[..count]);
        ctx.progress();
    }
    Ok(serde_json::from_slice(&body)?)
}

#[derive(Deserialize)]
struct Search {
    #[serde(default)]
    results: Vec<Location>,
}

#[derive(Deserialize)]
struct Location {
    latitude: f64,
    longitude: f64,
}

impl Location {
    fn valid(&self) -> bool {
        (-90.0..=90.0).contains(&self.latitude) && (-180.0..=180.0).contains(&self.longitude)
    }
}

#[derive(Deserialize)]
struct Forecast {
    hourly: Hourly,
}

#[derive(Deserialize)]
struct Hourly {
    time: Vec<i64>,
    temperature_2m: Vec<Option<f64>>,
    rain: Vec<Option<f64>>,
    precipitation_probability: Vec<Option<u64>>,
    weather_code: Vec<Option<u64>>,
}

impl Hourly {
    fn into_hours(self, ctx: &mut dyn Ctx<Response>) -> Result<Vec<Hour>, Error> {
        let len = self.time.len();
        if len == 0
            || [
                self.temperature_2m.len(),
                self.rain.len(),
                self.precipitation_probability.len(),
                self.weather_code.len(),
            ]
            .iter()
            .any(|count| *count != len)
        {
            return Err(Error::InvalidReply("hourly arrays are empty or misaligned"));
        }
        let mut hours = Vec::with_capacity(len);
        for (index, seconds) in self.time.into_iter().enumerate() {
            check_stopping(ctx)?;
            let time_ms = seconds
                .checked_mul(1000)
                .ok_or(Error::InvalidReply("hourly timestamp is out of range"))?;
            hours.push(Hour {
                time_ms,
                temperature_c: self.temperature_2m[index],
                rain_mm: self.rain[index],
                precipitation_probability_percent: self.precipitation_probability[index],
                weather_code: self.weather_code[index],
            });
            ctx.progress();
        }
        Ok(hours)
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let data = ctx.data_dir().to_path_buf();
    let jobs = jobs::Jobs::open(&data, ctx)?;
    let retention = setting(ctx, "job_memory_days", "7", |value| {
        value.parse::<u64>().ok()?.checked_mul(86_400)
    })?;
    jobs.prune(Duration::from_secs(retention), ctx)?;

    let forecast_url = setting(ctx, "forecast_url", "https://api.open-meteo.com", |url| {
        endpoint(url, "/v1/forecast")
    })?;
    let geocoding_url = setting(
        ctx,
        "geocoding_url",
        "https://geocoding-api.open-meteo.com",
        |url| endpoint(url, "/v1/search"),
    )?;
    let timeout = setting(ctx, "timeout_secs", "30", |value| {
        let duration = Duration::from_secs(value.parse().ok()?);
        (!duration.is_zero() && std::time::Instant::now().checked_add(duration).is_some())
            .then_some(duration)
    })?;
    let Request::Forecast { place, days } = request;
    let days = days.unwrap_or(7);
    if !(1..=16).contains(&days) {
        return Err(Error::InvalidDays(days));
    }
    let place = place.trim();
    if place.is_empty() || place.chars().any(char::is_control) {
        return Err(Error::InvalidPlace(place.into()));
    }

    let key = jobs::key(ctx.job_id());
    if let Some(reply) = jobs.reply(&key)? {
        return Ok(reply);
    }

    let result = jobs.fetch(&key, || {
        fetch(place, days, timeout, geocoding_url, forecast_url, ctx)
    })?;
    ctx.progress();
    ctx.log(Level::Info, &format!("Fetched forecast for {place:?}"));
    Ok(result)
}

fn fetch(
    place: &str,
    days: u64,
    timeout: Duration,
    geocoding_url: Uri,
    forecast_url: Uri,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let agent: Agent = Agent::config_builder()
        .timeout_global(Some(timeout))
        .build()
        .into();
    let coordinates = place.split_once(',').and_then(|(latitude, longitude)| {
        Some(Location {
            latitude: latitude.trim().parse().ok()?,
            longitude: longitude.trim().parse().ok()?,
        })
    });
    let location = match coordinates {
        Some(location) if location.valid() => location,
        Some(_) => return Err(Error::InvalidPlace(place.into())),
        None => {
            let search: Search = download(
                &agent,
                geocoding_url,
                &[("name", place), ("count", "1")],
                ctx,
            )?;
            let location = search
                .results
                .into_iter()
                .next()
                .ok_or_else(|| Error::TownNotFound(place.into()))?;
            if !location.valid() {
                return Err(Error::InvalidReply("geocoded coordinates are out of range"));
            }
            ctx.progress();
            location
        }
    };

    let forecast: Forecast = download(
        &agent,
        forecast_url,
        &[
            ("latitude", &location.latitude.to_string()),
            ("longitude", &location.longitude.to_string()),
            ("forecast_days", &days.to_string()),
            (
                "hourly",
                "temperature_2m,rain,precipitation_probability,weather_code",
            ),
            ("timeformat", "unixtime"),
        ],
        ctx,
    )?;
    Ok(Response {
        place: place.into(),
        latitude: location.latitude,
        longitude: location.longitude,
        hourly: forecast.hourly.into_hours(ctx)?,
    })
}
