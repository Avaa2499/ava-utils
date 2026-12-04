use au_core::{CrateAdapter, RealCtx};
use secret_finder::{Input, Request, Response};
use serde_json::Value;

use crate::args::path;

pub struct SecretFinder;

impl CrateAdapter for SecretFinder {
    fn name(&self) -> &'static str {
        "secret-finder"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../text/secret-finder/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let (command, args) = args.split_first().ok_or("no command given")?;
        if command != "scan" {
            return Err("unknown secret-finder command".into());
        }
        let [file] = args else {
            return Err("scan needs one text file".into());
        };
        if file.is_empty() {
            return Err("scan needs one text file".into());
        }
        let request = Request::Scan {
            input: Input::File(path(file)?),
        };
        serde_json::to_value(request).map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request =
            serde_json::from_value(request).map_err(|_| "invalid secret-finder request")?;
        let response: Response =
            secret_finder::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_file_path() {
        let args = ["scan".into(), "sample.txt".into()];
        let request = SecretFinder.parse_args(&args).unwrap();
        let request: Request = serde_json::from_value(request).unwrap();
        assert!(
            request
                == Request::Scan {
                    input: Input::File(std::env::current_dir().unwrap().join("sample.txt")),
                }
        );
    }

    #[test]
    fn rejects_bad_arguments() {
        for args in [
            &[][..],
            &["unknown", "sample.txt"],
            &["scan"],
            &["scan", ""],
            &["scan", "one", "two"],
        ] {
            let args: Vec<_> = args.iter().map(ToString::to_string).collect();
            assert!(SecretFinder.parse_args(&args).is_err());
        }
    }
}
