use au_core::{CrateAdapter, RealCtx};
use network_sensor::{Request, Response};
use serde_json::Value;

pub struct NetworkSensor;

impl CrateAdapter for NetworkSensor {
    fn name(&self) -> &'static str {
        "network-sensor"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../network/network-sensor/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("watch", []) => Request::Watch,
                ("watch", _) => return Err(format!("wrong number of arguments for {command}")),
                ("speed", []) => Request::Speed,
                ("speed", _) => return Err(format!("wrong number of arguments for {command}")),
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = network_sensor::run(request, ctx).map_err(|e| e.to_string())?;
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
        NetworkSensor.parse_args(&list)
    }

    #[test]
    fn parses_each_command() {
        assert_eq!(
            parse(&["speed"]).unwrap(),
            serde_json::to_value(Request::Speed).unwrap()
        );
        assert_eq!(
            parse(&["watch"]).unwrap(),
            serde_json::to_value(Request::Watch).unwrap()
        );
    }

    #[test]
    fn only_watch_is_over_time() {
        assert!(NetworkSensor.over_time("watch"));
        assert!(!NetworkSensor.over_time("speed"));
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["speed", "extra"]).is_err());
        assert!(parse(&["watch", "extra"]).is_err());
    }
}
