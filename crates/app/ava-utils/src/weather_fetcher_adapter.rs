use au_core::{CrateAdapter, RealCtx};
use serde_json::Value;
use weather_fetcher::{Request, Response};

use crate::args::count;

pub struct WeatherFetcher;

impl CrateAdapter for WeatherFetcher {
    fn name(&self) -> &'static str {
        "weather-fetcher"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../network/weather-fetcher/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("forecast", [place]) => Request::Forecast {
                    place: place.clone(),
                    days: None,
                },
                ("forecast", [place, days]) => Request::Forecast {
                    place: place.clone(),
                    days: Some(day_count(days)?),
                },
                ("forecast", _) => {
                    return Err(format!("wrong number of arguments for {command}"));
                }
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = weather_fetcher::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

fn day_count(text: &str) -> Result<u64, String> {
    match count(text) {
        Ok(days) if (1..=16).contains(&days) => Ok(days),
        _ => Err(format!("{text:?} is not a number of days from 1 to 16")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        WeatherFetcher.parse_args(&list)
    }

    fn json_of(request: Request) -> Value {
        serde_json::to_value(request).unwrap()
    }

    #[test]
    fn parses_each_command() {
        assert_eq!(
            parse(&["forecast", "Oslo"]).unwrap(),
            json_of(Request::Forecast {
                place: "Oslo".into(),
                days: None
            })
        );
        assert_eq!(
            parse(&["forecast", "51.5,-0.12", "16"]).unwrap(),
            json_of(Request::Forecast {
                place: "51.5,-0.12".into(),
                days: Some(16)
            })
        );
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["forecast"]).is_err());
        assert!(parse(&["forecast", "Oslo", "0"]).is_err());
        assert!(parse(&["forecast", "Oslo", "17"]).is_err());
        assert!(parse(&["forecast", "Oslo", "many"]).is_err());
        assert!(parse(&["forecast", "Oslo", "3", "4"]).is_err());
    }
}
