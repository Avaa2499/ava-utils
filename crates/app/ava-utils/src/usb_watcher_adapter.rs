use au_core::{CrateAdapter, RealCtx};
use serde_json::Value;
use usb_watcher::{Request, Response};

pub struct UsbWatcher;

impl CrateAdapter for UsbWatcher {
    fn name(&self) -> &'static str {
        "usb-watcher"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../system/usb-watcher/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("watch", []) => Request::Watch,
                ("watch", _) => return Err(format!("wrong number of arguments for {command}")),
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = usb_watcher::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }

    fn over_time(&self, command: &str) -> bool {
        command == "watch"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        UsbWatcher.parse_args(&list)
    }

    #[test]
    fn parses_watch() {
        assert_eq!(
            parse(&["watch"]).unwrap(),
            serde_json::to_value(Request::Watch).unwrap()
        );
        assert!(UsbWatcher.over_time("watch"));
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["watch", "extra"]).is_err());
        assert!(parse(&["bogus"]).is_err());
    }
}
