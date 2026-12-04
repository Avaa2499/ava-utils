use au_core::{CrateAdapter, RealCtx};
use hasher::{Algorithm, Request, Response};
use serde_json::Value;

use crate::args::path;

pub struct Hasher;

impl CrateAdapter for Hasher {
    fn name(&self) -> &'static str {
        "hasher"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../files/hasher/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let [command, rest @ ..] = args else {
            return Err("no command given".into());
        };

        let request = match (command.as_str(), rest) {
            ("hash", [file, options @ ..]) => Request::Hash {
                path: path(file)?,
                algorithm: algorithm(options)?,
            },
            ("verify", [file, expected, options @ ..]) => Request::Verify {
                path: path(file)?,
                algorithm: algorithm(options)?,
                expected: expected.clone(),
            },
            ("hash" | "verify", _) => {
                return Err(format!("wrong number of arguments for {command}"));
            }
            _ => return Err(format!("unknown command {command:?}")),
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = hasher::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

fn algorithm(options: &[String]) -> Result<Option<Algorithm>, String> {
    match options {
        [] => Ok(None),
        [flag, name] if flag == "--algorithm" => name
            .parse()
            .map(Some)
            .map_err(|e: hasher::Error| e.to_string()),
        _ => Err("expected --algorithm <blake3|sha256|md5>".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Request, String> {
        let args: Vec<String> = args.iter().map(|word| word.to_string()).collect();
        serde_json::from_value(Hasher.parse_args(&args)?).map_err(|error| error.to_string())
    }

    #[test]
    fn hash_resolves_a_relative_path_and_leaves_the_algorithm_unset() {
        assert_eq!(
            parse(&["hash", "file"]).unwrap(),
            Request::Hash {
                path: std::env::current_dir().unwrap().join("file"),
                algorithm: None,
            }
        );
    }

    #[test]
    fn verify_passes_through_the_expected_digest_and_algorithm() {
        assert_eq!(
            parse(&["verify", "/file", "123", "--algorithm", "md5"]).unwrap(),
            Request::Verify {
                path: "/file".into(),
                algorithm: Some(Algorithm::Md5),
                expected: "123".into(),
            }
        );
    }

    #[test]
    fn rejects_unknown_commands_algorithms_and_bad_argument_counts() {
        for args in [
            &[][..],
            &["unknown", "/file"],
            &["hash"],
            &["verify", "/file"],
            &["hash", "/file", "--algorithm"],
            &["hash", "/file", "--algorithm", "sha1"],
            &["hash", "/file", "--other", "md5"],
            &["hash", "/file", "--algorithm", "md5", "extra"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
