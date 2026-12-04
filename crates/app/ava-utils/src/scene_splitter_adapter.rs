use au_core::{CrateAdapter, RealCtx};
use scene_splitter::{Request, Response};
use serde_json::Value;

use crate::args::path;

pub struct SceneSplitter;

impl CrateAdapter for SceneSplitter {
    fn name(&self) -> &'static str {
        "scene-splitter"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../media/scene-splitter/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let (command, args) = args.split_first().ok_or("no command given")?;
        if command != "detect" {
            return Err(format!("unknown command {command:?}"));
        }
        let video = match args {
            [video] if !video.starts_with('-') => video,
            [end, video] if end == "--" => video,
            _ => return Err("detect needs one video file: detect <video>".into()),
        };
        serde_json::to_value(Request::Detect {
            video: path(video)?,
        })
        .map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request =
            serde_json::from_value(request).map_err(|error| error.to_string())?;
        let response: Response =
            scene_splitter::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &[&str]) -> Result<Value, String> {
        let args: Vec<_> = words.iter().map(|word| word.to_string()).collect();
        SceneSplitter.parse_args(&args)
    }

    #[test]
    fn parses_video_path() {
        for (args, name) in [
            (
                &["detect", "clip with spaces.mkv"][..],
                "clip with spaces.mkv",
            ),
            (&["detect", "--", "-clip.mkv"], "-clip.mkv"),
        ] {
            assert_eq!(
                parse(args).unwrap(),
                serde_json::json!({"Detect": {"video": path(name).unwrap()}}),
            );
        }
    }

    #[test]
    fn rejects_bad_arguments() {
        for args in [
            &[][..],
            &["split", "clip.mkv"],
            &["detect"],
            &["detect", "--"],
            &["detect", "--unknown"],
            &["detect", "one.mkv", "two.mkv"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
