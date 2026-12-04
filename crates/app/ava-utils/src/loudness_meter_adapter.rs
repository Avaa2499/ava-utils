use au_core::{CrateAdapter, RealCtx};
use loudness_meter::{Request, Response};
use serde_json::Value;

use crate::args::path;

pub struct LoudnessMeter;

impl CrateAdapter for LoudnessMeter {
    fn name(&self) -> &'static str {
        "loudness-meter"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../media/loudness-meter/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [command, input] if command == "measure" => Request::Measure {
                input: path(input)?,
            },
            [command, ..] if command == "measure" => {
                return Err("measure needs one audio file".into());
            }
            [command, ..] => return Err(format!("unknown command {command:?}")),
            [] => return Err("no command given".into()),
        };
        serde_json::to_value(request).map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request =
            serde_json::from_value(request).map_err(|error| error.to_string())?;
        let response: Response =
            loudness_meter::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Value, String> {
        LoudnessMeter.parse_args(&args.iter().map(|word| (*word).into()).collect::<Vec<_>>())
    }

    #[test]
    fn measure_resolves_a_relative_path() {
        assert_eq!(
            parse(&["measure", "audio file.wav"]).unwrap(),
            serde_json::json!({"Measure": {"input": path("audio file.wav").unwrap()}})
        );
    }

    #[test]
    fn rejects_unknown_commands_and_wrong_argument_counts() {
        for args in [
            &[][..],
            &["list"],
            &["measure"],
            &["measure", "one.wav", "two.wav"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
