use au_core::{CrateAdapter, RealCtx};
use downloader::Request;
use serde_json::{Value, json};

pub struct Downloader;

impl CrateAdapter for Downloader {
    fn name(&self) -> &'static str {
        "downloader"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../network/downloader/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("get", [url]) => Request::Get { url: url.clone() },
                ("get", _) => return Err(format!("wrong number of arguments for {command}")),
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    /// The path is shown as text (bad bytes replaced), not as the crate's byte list.
    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response = downloader::run(request, ctx).map_err(|e| e.to_string())?;
        Ok(json!({
            "path": response.path.to_string_lossy(),
            "warnings": response.warnings,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        Downloader.parse_args(&list)
    }

    #[test]
    fn parses_each_command() {
        assert_eq!(
            parse(&["get", "http://example.org/a"]).unwrap(),
            serde_json::to_value(Request::Get {
                url: "http://example.org/a".into()
            })
            .unwrap()
        );
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["get"]).is_err());
        assert!(parse(&["get", "a", "b"]).is_err());
    }
}
