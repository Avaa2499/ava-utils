use au_core::{CrateAdapter, RealCtx};
use drive_health_reader::{Request, Response};
use serde_json::Value;

pub struct DriveHealthReader;

impl CrateAdapter for DriveHealthReader {
    fn name(&self) -> &'static str {
        "drive-health-reader"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../system/drive-health-reader/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("read", []) => Request::Read,
                ("read", _) => return Err(format!("wrong number of arguments for {command}")),
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response =
            drive_health_reader::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        DriveHealthReader.parse_args(&list)
    }

    #[test]
    fn parses_each_command() {
        assert_eq!(
            parse(&["read"]).unwrap(),
            serde_json::to_value(Request::Read).unwrap()
        );
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["read", "extra"]).is_err());
    }
}
