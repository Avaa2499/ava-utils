use au_core::{CrateAdapter, RealCtx};
use ocr::{Image, Request, Response};
use serde_json::Value;

use crate::args::path;

pub struct Ocr;

impl CrateAdapter for Ocr {
    fn name(&self) -> &'static str {
        "ocr"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../images/ocr/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, file] if command == "read" => Request::Read {
                image: Image::File(path(file)?),
            },
            [command, ..] if command == "read" => return Err("read needs one image file".into()),
            [command, ..] => return Err(format!("unknown command {command:?}")),
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = ocr::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Value, String> {
        Ocr.parse_args(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn parses_read_with_an_absolute_image_path() {
        let request = serde_json::from_value(parse(&["read", "image.png"]).unwrap()).unwrap();
        let Request::Read { image } = request;
        let Image::File(file) = image else {
            panic!("expected image path");
        };
        assert_eq!(file, std::env::current_dir().unwrap().join("image.png"));
    }

    #[test]
    fn rejects_bad_arguments() {
        for args in [&[][..], &["unknown"], &["read"], &["read", "one", "two"]] {
            assert!(parse(args).is_err());
        }
    }
}
