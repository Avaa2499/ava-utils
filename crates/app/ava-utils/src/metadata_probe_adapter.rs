use au_core::{CrateAdapter, RealCtx};
use metadata_probe::{Request, Response};
use serde_json::Value;

use crate::args::path;

pub struct MetadataProbe;

impl CrateAdapter for MetadataProbe {
    fn name(&self) -> &'static str {
        "metadata-probe"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../files/metadata-probe/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let (command, args) = args.split_first().ok_or("no command given")?;
        if command != "probe" {
            return Err(format!("unknown command {command:?}"));
        }
        let mut paths = Vec::new();
        let mut only_problems = false;
        let mut positional = false;
        for arg in args {
            match arg.as_str() {
                "--" if !positional => positional = true,
                "--only-problems" if !positional => {
                    if only_problems {
                        return Err("--only-problems given twice".into());
                    }
                    only_problems = true;
                }
                _ if !positional && arg.starts_with('-') => {
                    return Err(format!("unknown option {arg:?}"));
                }
                _ => paths.push(path(arg)?),
            }
        }
        if paths.is_empty() {
            return Err("probe needs at least one file".into());
        }
        serde_json::to_value(Request::Probe {
            paths,
            only_problems,
        })
        .map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = metadata_probe::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Value, String> {
        MetadataProbe.parse_args(&args.iter().map(|arg| (*arg).into()).collect::<Vec<_>>())
    }

    #[test]
    fn accepts_multiple_paths_and_only_problems() {
        let result = parse(&[
            "probe",
            "--only-problems",
            "/tmp/photo.jpg",
            "/tmp/audio.mp3",
        ])
        .unwrap();
        assert_eq!(
            result,
            serde_json::json!({
                "Probe": {
                    "paths": ["/tmp/photo.jpg", "/tmp/audio.mp3"],
                    "only_problems": true
                }
            })
        );
    }

    #[test]
    fn resolves_relative_paths_and_accepts_dash_prefixed_names_after_separator() {
        let result = parse(&["probe", "--", "-file.jpg"]).unwrap();
        assert_eq!(result["Probe"]["only_problems"], false);
        let actual = result["Probe"]["paths"][0].as_str().unwrap();
        assert_eq!(std::path::Path::new(actual), path("-file.jpg").unwrap());
    }

    #[test]
    fn rejects_missing_paths_and_unknown_or_repeated_options() {
        for args in [
            &[][..],
            &["list"],
            &["probe"],
            &["probe", "--only-problems"],
            &["probe", "--bad", "photo.jpg"],
            &["probe", "--only-problems", "--only-problems", "photo.jpg"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
