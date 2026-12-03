use au_core::{CrateAdapter, RealCtx};
use serde_json::Value;
use web_searcher::{Request, Response};

pub struct WebSearcher;

impl CrateAdapter for WebSearcher {
    fn name(&self) -> &'static str {
        "web-searcher"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../network/web-searcher/manifest.toml")
    }

    /// The words are every argument after `search`, joined by single spaces.
    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, words @ ..] => match command.as_str() {
                "search" if !words.is_empty() => Request::Search {
                    words: words.join(" "),
                },
                "search" => return Err("search needs words".into()),
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = web_searcher::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        WebSearcher.parse_args(&list)
    }

    #[test]
    fn parses_each_command() {
        let one = serde_json::to_value(Request::Search {
            words: "rust".into(),
        })
        .unwrap();
        assert_eq!(parse(&["search", "rust"]).unwrap(), one);
        let many = serde_json::to_value(Request::Search {
            words: "rust async book".into(),
        })
        .unwrap();
        assert_eq!(parse(&["search", "rust", "async", "book"]).unwrap(), many);
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["search"]).is_err());
    }
}
