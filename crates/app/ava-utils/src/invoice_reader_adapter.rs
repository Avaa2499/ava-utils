use au_core::{CrateAdapter, RealCtx};
use invoice_reader::{Request, Response};
use serde_json::Value;

pub struct InvoiceReader;

impl CrateAdapter for InvoiceReader {
    fn name(&self) -> &'static str {
        "invoice-reader"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../money/invoice-reader/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, text] if command == "read" && !text.trim().is_empty() => {
                Request::Read { text: text.clone() }
            }
            [command, ..] if command == "read" => return Err("read needs one text argument".into()),
            [command, ..] => return Err(format!("unknown command {command:?}")),
        };
        serde_json::to_value(request).map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request =
            serde_json::from_value(request).map_err(|error| error.to_string())?;
        let response: Response =
            invoice_reader::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Value, String> {
        InvoiceReader.parse_args(&args.iter().map(ToString::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn preserves_multiline_receipt_text() {
        let text = "Shop\nTea 2.50\nTotal 2.50\n";
        let request: Request = serde_json::from_value(parse(&["read", text]).unwrap()).unwrap();
        assert_eq!(request, Request::Read { text: text.into() });
    }

    #[test]
    fn rejects_invalid_arguments() {
        for args in [
            &[][..],
            &["other"],
            &["read"],
            &["read", " "],
            &["read", "first", "second"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
