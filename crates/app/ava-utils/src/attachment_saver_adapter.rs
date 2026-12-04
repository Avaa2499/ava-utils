use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;

use attachment_saver::{Attachment, Request, Response};
use au_core::{CrateAdapter, RealCtx};
use serde_json::{Value, json};

pub struct AttachmentSaver;

impl CrateAdapter for AttachmentSaver {
    fn name(&self) -> &'static str {
        "attachment-saver"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../mail/attachment-saver/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        match args {
            [] => Err("no command given".into()),
            [command, id, file]
                if command == "save" && !id.trim().is_empty() && !file.is_empty() =>
            {
                let path = std::path::absolute(file).map_err(|error| error.to_string())?;
                // The crate process reads the caller's file after approval.
                Ok(json!({"parsed_mail_file": path, "message_id": id}))
            }
            [command, ..] if command == "save" => {
                Err("save needs a message ID and a mail-parser JSON file".into())
            }
            [command, ..] => Err(format!("unknown command {command:?}")),
        }
    }

    fn run(&self, payload: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request = decode_request(payload)?;
        let response: Response = attachment_saver::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

fn decode_request(payload: Value) -> Result<Request, String> {
    if let Some(path) = payload.get("parsed_mail_file") {
        let path = path
            .as_str()
            .map(PathBuf::from)
            .ok_or("expected a parsed mail file path")?;
        let message_id = payload
            .get("message_id")
            .and_then(Value::as_str)
            .ok_or("expected a message ID")?;
        let file = File::open(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        let mut parsed: Value = serde_json::from_reader(BufReader::new(file))
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let attachments = parsed
            .get_mut("attachments")
            .map(Value::take)
            .ok_or_else(|| format!("{}: missing attachments field", path.display()))?;
        let attachments: Vec<Attachment> = serde_json::from_value(attachments)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        return Ok(Request::Save {
            message_id: message_id.into(),
            attachments,
        });
    }
    serde_json::from_value(payload).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Value, String> {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        AttachmentSaver.parse_args(&args)
    }

    #[test]
    fn saves_the_absolute_path_for_reading_after_approval() {
        let payload = parse(&["save", "<source@example.invalid>", "parsed.json"]).unwrap();
        assert_eq!(
            payload,
            json!({
                "parsed_mail_file": std::env::current_dir().unwrap().join("parsed.json"),
                "message_id": "<source@example.invalid>",
            })
        );
    }

    #[test]
    fn accepts_the_typed_save_request_from_the_wire() {
        let request = Request::Save {
            message_id: "message".into(),
            attachments: vec![attachment_saver::Attachment {
                filename: Some("file.txt".into()),
                bytes: b"contents".to_vec(),
            }],
        };
        let payload = serde_json::to_value(&request).unwrap();
        assert_eq!(decode_request(payload).unwrap(), request);
    }

    #[test]
    fn rejects_bad_arguments() {
        for args in [
            &[][..],
            &["other"],
            &["save"],
            &["save", "id"],
            &["save", "id", ""],
            &["save", "", "parsed.json"],
            &["save", "id", "parsed.json", "extra"],
        ] {
            assert!(parse(args).is_err());
        }
    }
}
