use au_core::{CrateAdapter, RealCtx};
use keyword_extractor::{Request, Response};
use serde_json::Value;

pub struct KeywordExtractor;

impl CrateAdapter for KeywordExtractor {
    fn name(&self) -> &'static str {
        "keyword-extractor"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../text/keyword-extractor/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let (command, args) = args.split_first().ok_or("no command given")?;
        if command != "extract" {
            return Err(format!("unknown command {command:?}"));
        }
        let (text, use_model) = match args {
            [text] if text != "--model" => (text, false),
            [flag, text] if flag == "--model" => (text, true),
            _ => return Err("extract needs text and an optional leading --model flag".into()),
        };
        serde_json::to_value(Request::Extract {
            text: text.clone(),
            use_model,
        })
        .map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request = serde_json::from_value(request).map_err(|error| error.to_string())?;
        let response: Response =
            keyword_extractor::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Request, String> {
        let args: Vec<_> = args.iter().map(ToString::to_string).collect();
        serde_json::from_value(KeywordExtractor.parse_args(&args)?)
            .map_err(|error| error.to_string())
    }

    #[test]
    fn parses_statistics_and_model_requests() {
        for (args, use_model) in [
            (&["extract", "tax refund"][..], false),
            (&["extract", "--model", "tax refund"][..], true),
        ] {
            assert_eq!(
                parse(args).unwrap(),
                Request::Extract {
                    text: "tax refund".into(),
                    use_model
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
            &["extract", "--model"],
            &["extract", "--bad", "tax"],
            &["extract", "--model", "tax", "extra"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
