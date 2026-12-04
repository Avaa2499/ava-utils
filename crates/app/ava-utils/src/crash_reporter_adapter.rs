use au_core::{CrateAdapter, RealCtx};
use crash_reporter::{Request, Response, Signal};
use serde_json::Value;

pub struct CrashReporter;

impl CrateAdapter for CrashReporter {
    fn name(&self) -> &'static str {
        "crash-reporter"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../system/crash-reporter/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let [command, rest @ ..] = args else {
            return Err("no command given".into());
        };
        if command != "report" {
            return Err(format!("unknown command {command:?}"));
        }
        let [input] = rest else {
            return Err("report needs one JSON crash signal".into());
        };
        let signal = serde_json::from_str::<Signal>(input)
            .or_else(|_| serde_json::from_str(input).map(Signal::Crash))
            .map_err(|error| format!("invalid crash signal: {error}"))?;
        serde_json::to_value(Request::Report { signal }).map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request =
            serde_json::from_value(request).map_err(|error| error.to_string())?;
        let response: Response =
            crash_reporter::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Request, String> {
        let args: Vec<String> = args.iter().map(|arg| (*arg).into()).collect();
        serde_json::from_value(CrashReporter.parse_args(&args)?).map_err(|error| error.to_string())
    }

    #[test]
    fn parses_watchdog_and_runtime_signals() {
        let crash = r#"{"program":"worker","pid":22,"time_ms":1000,"source":"kernel","kind":"trap","detail":"trapped"}"#;
        assert_eq!(
            parse(&["report", crash]),
            parse(&["report", &format!(r#"{{"crash":{crash}}}"#)])
        );
        assert!(
            matches!(parse(&["report", crash]), Ok(Request::Report { signal: Signal::Crash(crash) }) if crash.pid == Some(22))
        );
        let error = r#"{"runtime_error":{"program":"worker","time_ms":1000,"detail":"still working stopped"}}"#;
        assert_eq!(
            parse(&["report", error]).unwrap(),
            Request::Report {
                signal: Signal::RuntimeError {
                    program: "worker".into(),
                    time_ms: 1000,
                    detail: "still working stopped".into(),
                }
            }
        );
    }

    #[test]
    fn rejects_unknown_commands_bad_json_and_wrong_argument_counts() {
        for args in [
            &[][..],
            &["list"],
            &["report"],
            &["report", "{}", "extra"],
            &["report", "{"],
            &["report", "{}"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
