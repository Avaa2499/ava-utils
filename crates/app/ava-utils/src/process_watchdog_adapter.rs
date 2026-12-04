use au_core::{CrateAdapter, RealCtx};
use process_watchdog::{Reading, Request, Response};
use serde_json::Value;

use crate::args::time_ms;

pub struct ProcessWatchdog;

fn time(text: &str) -> Result<u64, String> {
    u64::try_from(time_ms(text)?).map_err(|_| format!("{text:?} is before 1970"))
}

/// The reply of `process-lister list` (`{"processes": [...]}`) or just its list.
fn readings(file: &str) -> Result<Vec<Reading>, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    let mut value: Value = serde_json::from_str(&text).map_err(|e| format!("{file}: {e}"))?;
    if let Some(list) = value.get_mut("processes") {
        value = list.take();
    }
    serde_json::from_value(value).map_err(|e| format!("{file}: {e}"))
}

impl CrateAdapter for ProcessWatchdog {
    fn name(&self) -> &'static str {
        "process-watchdog"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../system/process-watchdog/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let [command, rest @ ..] = args else {
            return Err("no command given".into());
        };
        let request = match (command.as_str(), rest) {
            ("record", [at, file]) => Request::Record {
                at_ms: time(at)?,
                processes: readings(file)?,
            },
            ("usage", []) => Request::Usage { at_ms: None },
            ("usage", [at]) => Request::Usage {
                at_ms: Some(time(at)?),
            },
            ("crashes", [since]) => Request::Crashes {
                since_ms: time(since)?,
            },
            ("expect", [program]) => Request::Expect {
                program: program.clone(),
            },
            ("unexpect", [program]) => Request::Unexpect {
                program: program.clone(),
            },
            ("record" | "usage" | "crashes" | "expect" | "unexpect", _) => {
                return Err(format!("wrong number of arguments for {command}"));
            }
            _ => return Err(format!("unknown command {command:?}")),
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = process_watchdog::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Request, String> {
        let args: Vec<String> = args.iter().map(|word| word.to_string()).collect();
        serde_json::from_value(ProcessWatchdog.parse_args(&args)?).map_err(|e| e.to_string())
    }

    fn scratch(name: &str, text: &str) -> String {
        let path =
            std::env::temp_dir().join(format!("au-watchdog-adapter-{}-{name}", std::process::id()));
        std::fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_string()
    }

    const READING: &str = r#"{"pid":1,"name":"x","cpu_time_ms":2,"resident_memory_bytes":3,
        "start_time_ms":4,"uid":0,"owner":null}"#;

    fn x() -> Reading {
        Reading {
            pid: 1,
            name: "x".into(),
            cpu_time_ms: 2,
            resident_memory_bytes: 3,
            start_time_ms: 4,
        }
    }

    #[test]
    fn record_reads_a_process_lister_reply_or_a_bare_list() {
        let reply = scratch(
            "reply",
            &format!(r#"{{"processes":[{READING}],"warnings":[]}}"#),
        );
        let bare = scratch("bare", &format!("[{READING}]"));
        for file in [reply, bare] {
            assert_eq!(
                parse(&["record", "1796288400000", &file]).unwrap(),
                Request::Record {
                    at_ms: 1_796_288_400_000,
                    processes: vec![x()]
                }
            );
            let _ = std::fs::remove_file(file);
        }
    }

    #[test]
    fn the_other_commands_parse() {
        assert_eq!(parse(&["usage"]).unwrap(), Request::Usage { at_ms: None });
        assert_eq!(
            parse(&["usage", "2026-12-03T09:00:00Z"]).unwrap(),
            Request::Usage {
                at_ms: Some(1_796_288_400_000)
            }
        );
        assert_eq!(
            parse(&["crashes", "5"]).unwrap(),
            Request::Crashes { since_ms: 5 }
        );
        assert_eq!(
            parse(&["expect", "game"]).unwrap(),
            Request::Expect {
                program: "game".into()
            }
        );
        assert_eq!(
            parse(&["unexpect", "game"]).unwrap(),
            Request::Unexpect {
                program: "game".into()
            }
        );
    }

    #[test]
    fn bad_args_are_messages() {
        let bad_json = scratch("bad", "{nope");
        let missing = "/nonexistent/au-watchdog-readings";
        for args in [
            &[][..],
            &["bogus"],
            &["usage", "soon"],
            &["usage", "-1"],
            &["usage", "1", "2"],
            &["crashes"],
            &["crashes", "-5"],
            &["expect"],
            &["unexpect", "a", "b"],
            &["record", "1"],
            &["record", "x", missing],
            &["record", "1", missing],
            &["record", "1", &bad_json],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
        let _ = std::fs::remove_file(bad_json);
    }
}
