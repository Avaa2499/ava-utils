use au_core::{CrateAdapter, RealCtx};
use serde_json::Value;
use update_checker::{Request, Response};

pub struct UpdateChecker;

impl CrateAdapter for UpdateChecker {
    fn name(&self) -> &'static str {
        "update-checker"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../system/update-checker/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("check", []) => Request::Check,
                ("check", _) => return Err(format!("wrong number of arguments for {command}")),
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = update_checker::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        UpdateChecker.parse_args(&list)
    }

    #[test]
    fn parses_each_command() {
        assert_eq!(
            parse(&["check"]).unwrap(),
            serde_json::to_value(Request::Check).unwrap()
        );
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["check", "extra"]).is_err());
    }
}
