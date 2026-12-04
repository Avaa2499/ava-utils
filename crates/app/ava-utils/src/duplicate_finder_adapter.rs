use au_core::{CrateAdapter, RealCtx};
use duplicate_finder::{Request, Response};
use serde_json::Value;

use crate::args::path;

pub struct DuplicateFinder;

impl CrateAdapter for DuplicateFinder {
    fn name(&self) -> &'static str {
        "duplicate-finder"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../files/duplicate-finder/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let [command, files @ ..] = args else {
            return Err("no command given".into());
        };
        if command != "find" {
            return Err(format!("unknown command {command:?}"));
        }
        if files.is_empty() {
            return Err("give at least one file to compare".into());
        }
        let files = files
            .iter()
            .map(|file| path(file))
            .collect::<Result<_, _>>()?;
        serde_json::to_value(Request::Find { files }).map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request =
            serde_json::from_value(request).map_err(|error| error.to_string())?;
        let response: Response =
            duplicate_finder::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Request, String> {
        let args = args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        serde_json::from_value(DuplicateFinder.parse_args(&args)?)
            .map_err(|error| error.to_string())
    }

    #[test]
    fn resolves_each_input_path() {
        assert_eq!(
            parse(&["find", "first file", "/second"]).unwrap(),
            Request::Find {
                files: vec![
                    std::env::current_dir().unwrap().join("first file"),
                    "/second".into()
                ],
            },
        );
    }

    #[test]
    fn rejects_missing_arguments_and_other_commands() {
        for args in [&[][..], &["find"], &["delete", "file"], &["find", ""]] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
