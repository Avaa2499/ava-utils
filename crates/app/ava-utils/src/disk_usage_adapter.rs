use au_core::{CrateAdapter, RealCtx};
use disk_usage::{Request, Response};
use serde_json::Value;

use crate::args::path;

pub struct DiskUsage;

impl CrateAdapter for DiskUsage {
    fn name(&self) -> &'static str {
        "disk-usage"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../files/disk-usage/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("measure", [folder]) => Request::Measure {
                    folder: path(folder)?,
                },
                ("measure", _) => return Err("wrong number of arguments for measure".into()),
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = disk_usage::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        DiskUsage.parse_args(&list)
    }

    #[test]
    fn measure_takes_one_folder() {
        let want = Request::Measure {
            folder: "/tmp".into(),
        };
        assert_eq!(
            parse(&["measure", "/tmp"]).unwrap(),
            serde_json::to_value(want).unwrap()
        );
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["measure"]).is_err());
        assert!(parse(&["measure", "/a", "/b"]).is_err());
    }
}
