use au_core::{CrateAdapter, RealCtx};
use file_mover::{Conflict, Request, Response};
use serde_json::Value;
use std::path::PathBuf;

pub struct FileMover;

impl CrateAdapter for FileMover {
    fn name(&self) -> &'static str {
        "file-mover"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../files/file-mover/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let (command, rest) = args.split_first().ok_or("no command given")?;
        let request = match command.as_str() {
            "copy" | "move" => {
                let (conflict, rest) = match rest {
                    [flag, rest @ ..] if flag == "--keep-both" => (Conflict::KeepBoth, rest),
                    _ => (Conflict::Skip, rest),
                };
                let (destination, sources) = rest.split_first().ok_or("missing destination")?;
                let destination = path(destination)?;
                let files = paths(sources)?;
                if command == "copy" {
                    Request::Copy {
                        files,
                        destination,
                        conflict,
                    }
                } else {
                    Request::Move {
                        files,
                        destination,
                        conflict,
                    }
                }
            }
            "trash" => Request::Trash {
                files: paths(rest)?,
            },
            "delete" => match rest {
                [flag, files @ ..] if flag == "--confirm" => Request::Delete {
                    files: paths(files)?,
                    confirmed: true,
                },
                _ => return Err("delete requires --confirm and user approval".into()),
            },
            _ => return Err(format!("unknown command {command:?}")),
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = file_mover::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

fn path(value: &str) -> Result<PathBuf, String> {
    if value.starts_with('-') {
        return Err(format!(
            "unexpected option {value:?}; use ./ for a file starting with a dash"
        ));
    }
    crate::args::path(value)
}

fn paths(values: &[String]) -> Result<Vec<PathBuf>, String> {
    if values.is_empty() {
        return Err("select at least one file".into());
    }
    values.iter().map(|value| path(value)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Request, String> {
        let args = args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        serde_json::from_value(FileMover.parse_args(&args)?).map_err(|error| error.to_string())
    }

    #[test]
    fn parses_all_commands() {
        assert_eq!(
            parse(&["copy", "/dest", "/a", "/b"]).unwrap(),
            Request::Copy {
                files: vec!["/a".into(), "/b".into()],
                destination: "/dest".into(),
                conflict: Conflict::Skip,
            }
        );
        assert!(matches!(
            parse(&["move", "--keep-both", "/dest", "relative"]).unwrap(),
            Request::Move { files, conflict: Conflict::KeepBoth, .. } if files[0].is_absolute()
        ));
        assert_eq!(
            parse(&["trash", "/a"]).unwrap(),
            Request::Trash {
                files: vec!["/a".into()]
            }
        );
        assert_eq!(
            parse(&["delete", "--confirm", "/a"]).unwrap(),
            Request::Delete {
                files: vec!["/a".into()],
                confirmed: true
            }
        );
    }

    #[test]
    fn rejects_missing_files_and_unknown_options() {
        for args in [
            &[][..],
            &["bad"],
            &["copy", "/dest"],
            &["move", "--unknown", "/dest", "/a"],
            &["trash"],
            &["delete", "/a"],
            &["delete", "--confirm"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
