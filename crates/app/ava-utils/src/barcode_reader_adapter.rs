use au_core::{CrateAdapter, RealCtx};
use barcode_reader::{Request, Response};
use serde_json::Value;

use crate::args::path;

pub struct BarcodeReader;

impl CrateAdapter for BarcodeReader {
    fn name(&self) -> &'static str {
        "barcode-reader"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../images/barcode-reader/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [command, image] if command == "read" => Request::Read { path: path(image)? },
            [command, ..] if command == "read" => {
                return Err("read needs one image path".into());
            }
            [command, ..] => return Err(format!("unknown command {command:?}")),
            [] => return Err("no command given".into()),
        };
        serde_json::to_value(request).map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request =
            serde_json::from_value(request).map_err(|error| error.to_string())?;
        let response: Response =
            barcode_reader::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Request, String> {
        let args: Vec<String> = args.iter().map(|word| word.to_string()).collect();
        serde_json::from_value(BarcodeReader.parse_args(&args)?).map_err(|error| error.to_string())
    }

    #[test]
    fn read_resolves_a_relative_path() {
        assert_eq!(
            parse(&["read", "image.png"]).unwrap(),
            Request::Read {
                path: std::env::current_dir().unwrap().join("image.png"),
            }
        );
    }

    #[test]
    fn rejects_unknown_commands_and_bad_argument_counts() {
        for args in [
            &[][..],
            &["scan", "image.png"],
            &["read"],
            &["read", "a", "b"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
