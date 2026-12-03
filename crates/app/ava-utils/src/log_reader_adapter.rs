use au_core::{CrateAdapter, RealCtx};
use log_reader::{Request, Response};
use serde_json::Value;

use crate::args::{time_ms, value};

pub struct LogReader;

impl CrateAdapter for LogReader {
    fn name(&self) -> &'static str {
        "log-reader"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../system/log-reader/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, options @ ..] => match command.as_str() {
                "read" => read(options)?,
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = log_reader::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

fn read(options: &[String]) -> Result<Request, String> {
    let mut from_ms = None;
    let mut to_ms = None;
    let mut program = None;
    let mut priority = None;
    let mut options = options.iter();
    while let Some(flag) = options.next() {
        let twice = match flag.as_str() {
            "--from" => from_ms
                .replace(time_ms(value(flag, &mut options)?)?)
                .is_some(),
            "--to" => to_ms
                .replace(time_ms(value(flag, &mut options)?)?)
                .is_some(),
            "--program" => program
                .replace(value(flag, &mut options)?.clone())
                .is_some(),
            "--priority" => priority
                .replace(level(value(flag, &mut options)?)?)
                .is_some(),
            other => return Err(format!("unknown option {other:?}")),
        };
        if twice {
            return Err(format!("{flag} given twice"));
        }
    }
    Ok(Request::Read {
        from_ms,
        to_ms,
        program,
        priority,
    })
}

fn level(text: &str) -> Result<u8, String> {
    text.parse::<u8>()
        .ok()
        .filter(|p| *p <= 7)
        .ok_or_else(|| format!("{text:?} is not a priority from 0 to 7"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        LogReader.parse_args(&list)
    }

    fn json_of(request: Request) -> Value {
        serde_json::to_value(request).unwrap()
    }

    #[test]
    fn parses_each_command() {
        assert_eq!(
            parse(&["read"]).unwrap(),
            json_of(Request::Read {
                from_ms: None,
                to_ms: None,
                program: None,
                priority: None,
            })
        );
        assert_eq!(
            parse(&[
                "read",
                "--from",
                "1000",
                "--to",
                "1970-01-01T00:00:02Z",
                "--program",
                "sshd",
                "--priority",
                "3"
            ])
            .unwrap(),
            json_of(Request::Read {
                from_ms: Some(1000),
                to_ms: Some(2000),
                program: Some("sshd".into()),
                priority: Some(3),
            })
        );
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["read", "extra"]).is_err());
        assert!(parse(&["read", "--from"]).is_err());
        assert!(parse(&["read", "--from", "soon"]).is_err());
        assert!(parse(&["read", "--priority", "8"]).is_err());
        assert!(parse(&["read", "--priority", "-1"]).is_err());
        assert!(parse(&["read", "--program", "a", "--program", "b"]).is_err());
        assert!(parse(&["read", "--bogus", "1"]).is_err());
    }
}
