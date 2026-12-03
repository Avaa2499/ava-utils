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
                ("set", [kind, media_type, file]) if kind == "image" => {
                    let file = path(file)?;
                    let bytes =
                        std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
                    Request::Set(Content::Image {
                        media_type: media_type.clone(),
                        bytes,
                    })
                }
                ("set", _) => {
                    return Err("set needs: text <text>, or image <media-type> <file>".into());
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
        let file = std::env::temp_dir().join(format!("au-clip-adapter-{}", std::process::id()));
        std::fs::write(&file, [1u8, 2, 3]).unwrap();
        let parsed = parse(&["set", "image", "image/png", file.to_str().unwrap()]);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(
            parsed.unwrap(),
            json_of(Request::Set(Content::Image {
                media_type: "image/png".into(),
                bytes: vec![1, 2, 3],
            }))
        );
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["read", "extra"]).is_err());
        assert!(parse(&["set"]).is_err());
        assert!(parse(&["set", "text"]).is_err());
        assert!(parse(&["set", "text", "a", "b"]).is_err());
        assert!(parse(&["set", "image", "image/png"]).is_err());
        assert!(parse(&["set", "image", "image/png", "/nonexistent/au-file"]).is_err());
        assert!(parse(&["set", "video", "x"]).is_err());
    }
}
