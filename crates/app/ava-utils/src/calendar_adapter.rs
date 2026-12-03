use au_core::{CrateAdapter, RealCtx};
use calendar::{Request, Response};
use serde_json::Value;

use crate::args::{time_ms, value};

pub struct Calendar;

impl CrateAdapter for Calendar {
    fn name(&self) -> &'static str {
        "calendar"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../planning/calendar/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("between", [from, to]) => Request::Between {
                    from_ms: time_ms(from)?,
                    to_ms: time_ms(to)?,
                },
                ("add", [title, start, options @ ..]) => add(title, start, options)?,
                ("between" | "add", _) => {
                    return Err(format!("wrong number of arguments for {command}"));
                }
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = calendar::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

fn add(title: &str, start: &str, options: &[String]) -> Result<Request, String> {
    let mut options = options.iter().peekable();
    let end_ms = match options.next_if(|o| !o.starts_with("--")) {
        Some(end) => Some(time_ms(end)?),
        None => None,
    };
    let mut place = None;
    while let Some(flag) = options.next() {
        if flag != "--place" {
            return Err(format!("unknown option {flag:?}"));
        }
        if place.replace(value(flag, &mut options)?.clone()).is_some() {
            return Err(format!("{flag} given twice"));
        }
    }
    Ok(Request::Add {
        title: title.to_string(),
        start_ms: time_ms(start)?,
        end_ms,
        place,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn parse(list: &[&str]) -> Result<Value, String> {
        Calendar.parse_args(&args(list))
    }

    #[test]
    fn between_takes_ms_or_rfc3339() {
        let want = serde_json::to_value(Request::Between {
            from_ms: 1_000,
            to_ms: 1_796_288_400_000,
        })
        .unwrap();
        assert_eq!(parse(&["between", "1000", "1796288400000"]).unwrap(), want);
        let rfc = parse(&["between", "1970-01-01T00:00:01Z", "2026-12-03T09:00:00Z"]).unwrap();
        assert_eq!(rfc, want);
    }

    #[test]
    fn add_forms() {
        let plain = Request::Add {
            title: "x".into(),
            start_ms: 5,
            end_ms: None,
            place: None,
        };
        assert_eq!(
            parse(&["add", "x", "5"]).unwrap(),
            serde_json::to_value(plain).unwrap()
        );
        let full = Request::Add {
            title: "x".into(),
            start_ms: 5,
            end_ms: Some(9),
            place: Some("home".into()),
        };
        assert_eq!(
            parse(&["add", "x", "5", "9", "--place", "home"]).unwrap(),
            serde_json::to_value(full).unwrap()
        );
        assert!(parse(&["add", "x", "5", "--place", "home"]).is_ok());
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["between", "1"]).is_err());
        assert!(parse(&["between", "1", "soon"]).is_err());
        assert!(parse(&["add", "x"]).is_err());
        assert!(parse(&["add", "x", "5", "9", "10"]).is_err());
        assert!(parse(&["add", "x", "5", "--place"]).is_err());
        assert!(parse(&["add", "x", "5", "--place", "a", "--place", "b"]).is_err());
        assert!(parse(&["add", "x", "5", "--where", "a"]).is_err());
    }
}
