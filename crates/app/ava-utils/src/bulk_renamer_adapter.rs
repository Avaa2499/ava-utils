use au_core::{CrateAdapter, RealCtx};
use bulk_renamer::{Input, Name, Request};
use serde_json::Value;

use crate::args::path;

pub struct BulkRenamer;

impl CrateAdapter for BulkRenamer {
    fn name(&self) -> &'static str {
        "bulk-renamer"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../files/bulk-renamer/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let [command, rest @ ..] = args else {
            return Err("no command given".into());
        };
        let request = match (command.as_str(), rest) {
            ("preview", [flag, pattern, files @ ..])
                if flag == "--pattern" && !files.is_empty() =>
            {
                Request::Preview {
                    input: Input::Pattern {
                        files: files
                            .iter()
                            .map(|file| path(file))
                            .collect::<Result<_, _>>()?,
                        pattern: pattern.clone(),
                    },
                }
            }
            ("preview", [flag, ..]) if flag == "--pattern" => {
                return Err("expected --pattern <pattern> <file>...".into());
            }
            ("preview", _) => Request::Preview {
                input: Input::Names(names(rest)?),
            },
            ("apply", _) => Request::Apply {
                names: names(rest)?,
            },
            ("undo", [id]) if !id.is_empty() => Request::Undo {
                batch_id: id.clone(),
            },
            ("undo", _) => return Err("expected undo <batch ID>".into()),
            _ => return Err(format!("unknown command {command:?}")),
        };
        serde_json::to_value(request).map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request = serde_json::from_value(request).map_err(|error| error.to_string())?;
        let response = bulk_renamer::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

fn names(args: &[String]) -> Result<Vec<Name>, String> {
    if args.is_empty() || !args.len().is_multiple_of(2) {
        return Err("expected one or more <file> <new name> pairs".into());
    }
    args.as_chunks::<2>()
        .0
        .iter()
        .map(|[file, new_name]| {
            Ok(Name {
                file: path(file)?,
                new_name: new_name.clone(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Request, String> {
        let args: Vec<_> = args.iter().map(|word| word.to_string()).collect();
        serde_json::from_value(BulkRenamer.parse_args(&args)?).map_err(|error| error.to_string())
    }

    #[test]
    fn parses_each_command_and_resolves_source_paths() {
        let file = std::env::current_dir().unwrap().join("old");
        let names = vec![Name {
            file: file.clone(),
            new_name: "new".into(),
        }];
        assert_eq!(
            parse(&["preview", "old", "new"]).unwrap(),
            Request::Preview {
                input: Input::Names(names.clone()),
            }
        );
        assert_eq!(
            parse(&["apply", "old", "new"]).unwrap(),
            Request::Apply { names }
        );
        assert_eq!(
            parse(&["preview", "--pattern", "{n}", "old"]).unwrap(),
            Request::Preview {
                input: Input::Pattern {
                    files: vec![file],
                    pattern: "{n}".into()
                },
            }
        );
        assert_eq!(
            parse(&["undo", "job"]).unwrap(),
            Request::Undo {
                batch_id: "job".into()
            }
        );
    }

    #[test]
    fn rejects_argument_errors() {
        for invalid in [
            &[][..],
            &["unknown"],
            &["preview"],
            &["preview", "--pattern", "{n}"],
            &["apply", "old"],
            &["undo"],
            &["undo", "a", "b"],
        ] {
            assert!(parse(invalid).is_err(), "{invalid:?}");
        }
    }
}
