use au_core::{CrateAdapter, RealCtx};
use document_converter::{Request, Response};
use serde_json::Value;

use crate::args::path;

pub struct DocumentConverter;

impl CrateAdapter for DocumentConverter {
    fn name(&self) -> &'static str {
        "document-converter"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../text/document-converter/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let (command, args) = args.split_first().ok_or("no command given")?;
        let request = match (command.as_str(), args) {
            ("split", [input, pages, output]) => Request::Split {
                input: path(input)?,
                pages: pages.clone(),
                output: output.clone(),
            },
            ("join", [output, inputs @ ..]) if inputs.len() >= 2 => Request::Join {
                inputs: inputs
                    .iter()
                    .map(|input| path(input))
                    .collect::<Result<_, _>>()?,
                output: output.clone(),
            },
            ("fill", [input, fields, output]) => Request::Fill {
                input: path(input)?,
                fields: path(fields)?,
                output: output.clone(),
            },
            ("images-to-pdf", [output, images @ ..]) if !images.is_empty() => {
                Request::ImagesToPdf {
                    images: images
                        .iter()
                        .map(|image| path(image))
                        .collect::<Result<_, _>>()?,
                    output: output.clone(),
                }
            }
            ("convert-ebook", [input, output]) => Request::ConvertEbook {
                input: path(input)?,
                output: output.clone(),
            },
            ("split" | "join" | "fill" | "images-to-pdf" | "convert-ebook", _) => {
                return Err(format!("wrong number of arguments for {command}"));
            }
            _ => return Err(format!("unknown command {command:?}")),
        };
        serde_json::to_value(request).map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request =
            serde_json::from_value(request).map_err(|error| error.to_string())?;
        let response: Response =
            document_converter::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Request, String> {
        let args: Vec<_> = args.iter().map(ToString::to_string).collect();
        serde_json::from_value(DocumentConverter.parse_args(&args)?)
            .map_err(|error| error.to_string())
    }

    #[test]
    fn parses_all_commands_and_resolves_input_paths() {
        for (args, expected) in [
            (
                &["split", "a.pdf", "1,4-5", "out.pdf"][..],
                Request::Split {
                    input: path("a.pdf").unwrap(),
                    pages: "1,4-5".into(),
                    output: "out.pdf".into(),
                },
            ),
            (
                &["join", "out.pdf", "a.pdf", "b.pdf"][..],
                Request::Join {
                    inputs: vec![path("a.pdf").unwrap(), path("b.pdf").unwrap()],
                    output: "out.pdf".into(),
                },
            ),
            (
                &["fill", "a.pdf", "data.xfdf", "out.pdf"][..],
                Request::Fill {
                    input: path("a.pdf").unwrap(),
                    fields: path("data.xfdf").unwrap(),
                    output: "out.pdf".into(),
                },
            ),
            (
                &["images-to-pdf", "out.pdf", "image.png"][..],
                Request::ImagesToPdf {
                    images: vec![path("image.png").unwrap()],
                    output: "out.pdf".into(),
                },
            ),
            (
                &["convert-ebook", "book.epub", "book.mobi"][..],
                Request::ConvertEbook {
                    input: path("book.epub").unwrap(),
                    output: "book.mobi".into(),
                },
            ),
        ] {
            assert_eq!(parse(args).unwrap(), expected);
        }
    }

    #[test]
    fn rejects_bad_arguments() {
        for args in [
            &[][..],
            &["unknown"],
            &["split", "in.pdf", "1"],
            &["join", "out.pdf", "a.pdf"],
            &["fill", "in.pdf", "out.pdf"],
            &["images-to-pdf", "out.pdf"],
            &["convert-ebook"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
