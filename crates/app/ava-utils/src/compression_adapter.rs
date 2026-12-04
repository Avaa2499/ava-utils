use au_core::{CrateAdapter, RealCtx};
use compression::{Error, Request, Response};
use serde_json::Value;

use crate::args::path;

pub struct Compression;

impl CrateAdapter for Compression {
    fn name(&self) -> &'static str {
        "compression"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../files/compression/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let [command, rest @ ..] = args else {
            return Err("no command given".into());
        };
        let request = match (command.as_str(), rest) {
            ("list", [archive]) => Request::List {
                archive: path(archive)?,
            },
            ("unpack", [archive]) => Request::Unpack {
                archive: path(archive)?,
            },
            ("pack", [format, first, rest @ ..]) => Request::Pack {
                format: format.parse().map_err(|error: Error| error.to_string())?,
                files: std::iter::once(first)
                    .chain(rest)
                    .map(|file| path(file))
                    .collect::<Result<_, _>>()?,
            },
            ("list" | "unpack" | "pack", _) => {
                return Err(format!("wrong number of arguments for {command}"));
            }
            _ => return Err(format!("unknown command {command:?}")),
        };
        serde_json::to_value(request).map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request =
            serde_json::from_value(request).map_err(|error| error.to_string())?;
        let response: Response =
            compression::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use compression::Format;

    fn parse(args: &[&str]) -> Result<Request, String> {
        let args: Vec<String> = args.iter().map(|word| word.to_string()).collect();
        serde_json::from_value(Compression.parse_args(&args)?).map_err(|error| error.to_string())
    }

    #[test]
    fn parses_all_commands_and_resolves_relative_paths() {
        let current = std::env::current_dir().unwrap();
        assert_eq!(
            parse(&["list", "archive.zip"]).unwrap(),
            Request::List {
                archive: current.join("archive.zip")
            }
        );
        assert_eq!(
            parse(&["unpack", "archive.zip"]).unwrap(),
            Request::Unpack {
                archive: current.join("archive.zip")
            }
        );
        assert_eq!(
            parse(&["pack", "tar.gz", "first", "second"]).unwrap(),
            Request::Pack {
                format: Format::TarGz,
                files: vec![current.join("first"), current.join("second")],
            }
        );
    }

    #[test]
    fn rejects_bad_arguments() {
        for args in [
            &[][..],
            &["unknown", "file.zip"],
            &["list"],
            &["unpack", "first", "second"],
            &["pack", "zip"],
            &["pack", "rar", "first"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
