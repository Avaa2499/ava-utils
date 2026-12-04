use au_core::{CrateAdapter, RealCtx};
use mail_parser::{Request, Response, Source};
use serde_json::Value;

pub struct MailParser;

impl CrateAdapter for MailParser {
    fn name(&self) -> &'static str {
        "mail-parser"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../mail/mail-parser/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("parse", [path]) if !path.is_empty() => Request::Parse {
                    source: Source::File(std::path::absolute(path).map_err(|e| e.to_string())?),
                },
                ("parse", _) => return Err("parse needs one message file".into()),
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = mail_parser::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Value, String> {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        MailParser.parse_args(&args)
    }

    #[test]
    fn parse_serializes_the_callers_file_path() {
        let request = serde_json::from_value::<Request>(parse(&["parse", "message.eml"]).unwrap());
        assert_eq!(
            request.unwrap(),
            Request::Parse {
                source: Source::File(std::env::current_dir().unwrap().join("message.eml")),
            }
        );
    }

    #[test]
    fn rejects_bad_arguments() {
        for args in [
            &[][..],
            &["unknown"],
            &["parse"],
            &["parse", ""],
            &["parse", "first.eml", "second.eml"],
        ] {
            assert!(parse(args).is_err());
        }
    }
}
