use au_core::{CrateAdapter, RealCtx};
use clipboard::{Content, Request, Response};
use serde_json::Value;

use crate::args::path;

pub struct Clipboard;

impl CrateAdapter for Clipboard {
    fn name(&self) -> &'static str {
        "clipboard"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../system/clipboard/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("read", []) => Request::Read,
                ("set", [kind, text]) if kind == "text" => {
                    Request::Set(Content::Text(text.clone()))
                }
                ("set", [kind, file]) if kind == "image" => {
                    let file = path(file)?;
                    let bytes =
                        std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
                    Request::Set(
                        Content::image_from_bytes(bytes)
                            .map_err(|e| format!("{}: {e}", file.display()))?,
                    )
                }
                ("set", _) => {
                    return Err("set needs: text <text>, or image <file>".into());
                }
                ("read", _) => return Err(format!("wrong number of arguments for {command}")),
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = clipboard::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        Clipboard.parse_args(&list)
    }

    fn json_of(request: Request) -> Value {
        serde_json::to_value(request).unwrap()
    }

    #[test]
    fn parses_each_command() {
        assert_eq!(parse(&["read"]).unwrap(), json_of(Request::Read));
        assert_eq!(
            parse(&["set", "text", "hi"]).unwrap(),
            json_of(Request::Set(Content::Text("hi".into())))
        );
    }

    #[test]
    fn detects_image_from_content_and_rejects_non_images() {
        let file = std::env::temp_dir().join(format!("au-clip-adapter-{}.txt", std::process::id()));
        let bytes = b"P6\n1 1\n255\n\xff\x00\x00";
        let args = ["set", "image", file.to_str().unwrap()];
        std::fs::write(&file, bytes).unwrap();
        let parsed = parse(&args);
        std::fs::write(&file, b"plain text").unwrap();
        let rejected = parse(&args);
        std::fs::write(&file, b"P6\n1 1\n255\n").unwrap();
        let truncated = parse(&args);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(
            parsed.unwrap(),
            json_of(Request::Set(Content::Image {
                media_type: "image/x-portable-anymap".into(),
                bytes: bytes.to_vec(),
            }))
        );
        for result in [rejected, truncated] {
            let error = result.unwrap_err();
            assert!(error.contains(file.to_str().unwrap()));
            assert!(error.contains("not a supported image"));
        }
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["read", "extra"]).is_err());
        assert!(parse(&["set"]).is_err());
        assert!(parse(&["set", "text"]).is_err());
        assert!(parse(&["set", "text", "a", "b"]).is_err());
        assert!(parse(&["set", "image"]).is_err());
        assert!(parse(&["set", "image", "/nonexistent/au-file"]).is_err());
        assert!(parse(&["set", "image", "image/png", "/nonexistent/au-file"]).is_err());
        assert!(parse(&["set", "video", "x"]).is_err());
    }
}
