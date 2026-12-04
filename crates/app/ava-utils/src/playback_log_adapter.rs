use au_core::{CrateAdapter, RealCtx};
use playback_log::{PlayerReport, Request};
use serde_json::Value;

use crate::args::count;

pub struct PlaybackLog;

impl CrateAdapter for PlaybackLog {
    fn name(&self) -> &'static str {
        "playback-log"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../media/playback-log/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let (command, args) = args.split_first().ok_or("no command given")?;
        let request = match (command.as_str(), args) {
            ("record", [event]) => Request::Record(
                serde_json::from_str(event)
                    .map_err(|error| format!("invalid player report: {error}"))?,
            ),
            ("history", []) => Request::History,
            ("unfinished", []) => Request::Unfinished,
            ("most-skipped", []) => Request::MostSkipped,
            ("stats", []) => Request::Stats { as_of_ms: None },
            ("stats", [ms]) => Request::Stats {
                as_of_ms: Some(count(ms)?),
            },
            ("delete", [all]) if all == "--all" => Request::Delete { id: None },
            ("delete", [id]) => Request::Delete {
                id: Some(count(id)?),
            },
            ("record" | "history" | "unfinished" | "most-skipped" | "stats" | "delete", _) => {
                return Err(format!("wrong number of arguments for {command}"));
            }
            _ => return Err(format!("unknown command {command:?}")),
        };
        serde_json::to_value(request).map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request = decode(request)?;
        let response = playback_log::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

fn decode(value: Value) -> Result<Request, String> {
    // A player report can be handed directly to the adapter by the wiring.
    if value.get("action").is_some() {
        serde_json::from_value::<PlayerReport>(value).map(Request::Record)
    } else {
        serde_json::from_value(value)
    }
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(args: &[&str]) -> Result<Value, String> {
        PlaybackLog.parse_args(&args.iter().map(|arg| (*arg).into()).collect::<Vec<_>>())
    }

    #[test]
    fn parses_every_command() {
        assert_eq!(parse(&["history"]).unwrap(), json!("History"));
        assert_eq!(parse(&["unfinished"]).unwrap(), json!("Unfinished"));
        assert_eq!(parse(&["most-skipped"]).unwrap(), json!("MostSkipped"));
        assert_eq!(
            parse(&["stats"]).unwrap(),
            json!({"Stats": {"as_of_ms": null}})
        );
        assert_eq!(
            parse(&["stats", "99"]).unwrap(),
            json!({"Stats": {"as_of_ms": 99}})
        );
        assert_eq!(
            parse(&["delete", "4"]).unwrap(),
            json!({"Delete": {"id": 4}})
        );
        assert_eq!(
            parse(&["delete", "--all"]).unwrap(),
            json!({"Delete": {"id": null}})
        );
    }

    #[test]
    fn accepts_a_player_response_directly_or_as_a_cli_argument() {
        let report = player::Response {
            file: "test.flac".into(),
            action: player::Action::Skipped { from_ms: 123 },
            position_ms: 456,
            time_ms: 789,
            warnings: vec![],
        };
        let value = serde_json::to_value(report).unwrap();
        let direct = decode(value.clone()).unwrap();
        let cli = decode(parse(&["record", &value.to_string()]).unwrap()).unwrap();
        assert_eq!(direct, cli);
        let Request::Record(report) = direct else {
            panic!("expected player report");
        };
        assert_eq!(
            report.action,
            playback_log::Action::Skipped { from_ms: 123 }
        );
        assert_eq!(report.position_ms, 456);
    }

    #[test]
    fn rejects_bad_arguments() {
        for args in [
            &[][..],
            &["play"],
            &["record", "{"],
            &["record"],
            &["stats", "-1"],
            &["delete", "--other"],
            &["history", "extra"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
