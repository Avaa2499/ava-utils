use au_core::{CrateAdapter, RealCtx};
use bluetooth::{Request, Response};
use serde_json::Value;

pub struct Bluetooth;

impl CrateAdapter for Bluetooth {
    fn name(&self) -> &'static str {
        "bluetooth"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../system/bluetooth/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("list", []) => Request::List,
                ("watch", []) => Request::Watch,
                ("list" | "watch", _) => {
                    return Err(format!("wrong number of arguments for {command}"));
                }
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request = serde_json::from_value(request).map_err(|error| error.to_string())?;
        let response: Response = bluetooth::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }

    fn over_time(&self, command: &str) -> bool {
        command == "watch"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Value, String> {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        Bluetooth.parse_args(&args)
    }

    #[test]
    fn parses_list_and_watch() {
        for (command, request) in [("list", Request::List), ("watch", Request::Watch)] {
            assert_eq!(
                parse(&[command]).unwrap(),
                serde_json::to_value(request).unwrap()
            );
        }
        assert!(!Bluetooth.over_time("list"));
        assert!(Bluetooth.over_time("watch"));
        assert!(au_core::manifest_listener(Bluetooth.manifest()));
    }

    #[test]
    fn rejects_missing_unknown_and_extra_arguments() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["pair"]).is_err());
        assert!(parse(&["list", "extra"]).is_err());
        assert!(parse(&["watch", "extra"]).is_err());
    }
}
