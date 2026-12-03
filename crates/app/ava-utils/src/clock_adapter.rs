use au_core::{CrateAdapter, RealCtx};
use clock::{Missed, Request, Response};
use serde_json::Value;

use crate::args::count;

pub struct Clock;

impl CrateAdapter for Clock {
    fn name(&self) -> &'static str {
        "clock"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../system/clock/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("add", words) if !words.is_empty() => add(words)?,
                ("list", []) => Request::List,
                ("failed", []) => Request::Failed,
                ("remove", [id]) => Request::Remove { id: count(id)? },
                ("listen", []) => Request::Listen,
                ("add" | "list" | "failed" | "remove" | "listen", _) => {
                    return Err(format!("wrong number of arguments for {command}"));
                }
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = clock::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }

    fn over_time(&self, command: &str) -> bool {
        command == "listen"
    }
}

/// `add <schedule words...> [--missed skip|once|every]`: the schedule may be one quoted
/// argument or several words.
fn add(words: &[String]) -> Result<Request, String> {
    let mut schedule = Vec::new();
    let mut missed = None;
    let mut words = words.iter();
    while let Some(word) = words.next() {
        if word != "--missed" {
            schedule.push(word.as_str());
            continue;
        }
        let value = crate::args::value(word, &mut words)?;
        let parsed = match value.as_str() {
            "skip" => Missed::Skip,
            "once" => Missed::Once,
            "every" => Missed::Every,
            other => {
                return Err(format!(
                    "--missed must be skip, once or every, not {other:?}"
                ));
            }
        };
        if missed.replace(parsed).is_some() {
            return Err("--missed given twice".into());
        }
    }
    if schedule.is_empty() {
        return Err("add needs a schedule".into());
    }
    Ok(Request::Add {
        schedule: schedule.join(" "),
        missed: missed.unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        Clock.parse_args(&list)
    }

    fn request(request: Request) -> Value {
        serde_json::to_value(request).unwrap()
    }

    #[test]
    fn parses_each_command() {
        assert_eq!(parse(&["list"]).unwrap(), request(Request::List));
        assert_eq!(parse(&["failed"]).unwrap(), request(Request::Failed));
        assert_eq!(parse(&["listen"]).unwrap(), request(Request::Listen));
        assert_eq!(
            parse(&["remove", "3"]).unwrap(),
            request(Request::Remove { id: 3 })
        );
    }

    #[test]
    fn add_takes_one_argument_or_several_words() {
        let expected = request(Request::Add {
            schedule: "every 5 minutes".into(),
            missed: Missed::Once,
        });
        assert_eq!(
            parse(&["add", "every 5 minutes", "--missed", "once"]).unwrap(),
            expected
        );
        assert_eq!(
            parse(&["add", "every", "5", "minutes", "--missed", "once"]).unwrap(),
            expected
        );
        assert_eq!(
            parse(&["add", "every day at 09:00"]).unwrap(),
            request(Request::Add {
                schedule: "every day at 09:00".into(),
                missed: Missed::Skip,
            })
        );
    }

    #[test]
    fn only_listen_is_over_time() {
        assert!(Clock.over_time("listen"));
        assert!(!Clock.over_time("add"));
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["add"]).is_err());
        assert!(parse(&["add", "--missed", "once"]).is_err());
        assert!(parse(&["add", "x", "--missed", "never"]).is_err());
        assert!(parse(&["remove", "x"]).is_err());
        assert!(parse(&["list", "extra"]).is_err());
        assert!(parse(&["bogus"]).is_err());
    }
}
