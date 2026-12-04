use au_core::{CrateAdapter, RealCtx};
use serde_json::Value;
use text_extractor::{Request, Response};

use crate::args::{count, path};

pub struct TextExtractor;

impl CrateAdapter for TextExtractor {
    fn name(&self) -> &'static str {
        "text-extractor"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../text/text-extractor/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let (command, args) = args.split_first().ok_or("no command given")?;
        if command != "extract" {
            return Err(format!("unknown command {command:?}"));
        }
        let (file, rate) = match args {
            [file] if !file.is_empty() => (file, None),
            [file, rate] if !file.is_empty() => (file, Some(count(rate)?)),
            _ => return Err("extract needs a file and an optional words-per-minute value".into()),
        };
        if rate == Some(0) {
            return Err("words per minute must be greater than zero".into());
        }
        let request = Request::Extract {
            path: path(file)?,
            words_per_minute: rate,
        };
        serde_json::to_value(request).map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request =
            serde_json::from_value(request).map_err(|error| error.to_string())?;
        let response: Response =
            text_extractor::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Request, String> {
        let args: Vec<_> = args.iter().map(ToString::to_string).collect();
        serde_json::from_value(TextExtractor.parse_args(&args)?).map_err(|error| error.to_string())
    }

    #[test]
    fn parses_absolute_path_and_optional_speed() {
        for (args, words_per_minute) in [
            (&["extract", "document.md"][..], None),
            (&["extract", "document.md", "100"][..], Some(100)),
        ] {
            assert_eq!(
                parse(args).unwrap(),
                Request::Extract {
                    path: path("document.md").unwrap(),
                    words_per_minute,
                }
            );
        }
    }

    #[test]
    fn rejects_invalid_arguments() {
        for args in [
            &[][..],
            &["unknown"],
            &["extract"],
            &["extract", ""],
            &["extract", "document.md", "0"],
            &["extract", "document.md", "-1"],
            &["extract", "document.md", "fast"],
            &["extract", "document.md", "2", "extra"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
