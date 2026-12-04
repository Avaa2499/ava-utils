use au_core::{CrateAdapter, RealCtx};
use camera_capture::{Request, Response};
use serde_json::Value;

use crate::args::{count, path};

pub struct CameraCapture;

impl CrateAdapter for CameraCapture {
    fn name(&self) -> &'static str {
        "camera-capture"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../media/camera-capture/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let (command, args) = args.split_first().ok_or("no command given")?;
        let request = match command.as_str() {
            "photo" => Request::Photo {
                camera: camera(args)?,
            },
            "video" => {
                let (length, args) = args
                    .split_first()
                    .ok_or("video needs a length in milliseconds")?;
                Request::Video {
                    camera: camera(args)?,
                    length_ms: count(length)?,
                }
            }
            _ => return Err(format!("unknown command {command:?}")),
        };
        serde_json::to_value(request).map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request =
            serde_json::from_value(request).map_err(|error| error.to_string())?;
        let response: Response =
            camera_capture::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

fn camera(args: &[String]) -> Result<Option<std::path::PathBuf>, String> {
    match args {
        [] => Ok(None),
        [camera] if !camera.is_empty() && !camera.starts_with('-') => path(camera).map(Some),
        _ => Err("expected one camera device path".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Value, String> {
        CameraCapture.parse_args(&args.iter().map(|word| (*word).into()).collect::<Vec<_>>())
    }

    #[test]
    fn parses_photo_and_timed_video() {
        assert_eq!(
            parse(&["photo"]).unwrap(),
            serde_json::json!({"Photo": {"camera": null}}),
        );
        assert_eq!(
            parse(&["video", "2200"]).unwrap(),
            serde_json::json!({"Video": {"camera": null, "length_ms": 2200}}),
        );
        assert_eq!(
            parse(&["video", "2200", "camera with spaces"]).unwrap(),
            serde_json::json!({"Video": {
                "camera": path("camera with spaces").unwrap(),
                "length_ms": 2200,
            }}),
        );
        assert_eq!(
            parse(&["photo", "/fake/camera"]).unwrap(),
            serde_json::json!({"Photo": {"camera": "/fake/camera"}}),
        );
    }

    #[test]
    fn rejects_bad_arguments() {
        for args in [
            &[][..],
            &["list"],
            &["photo", ""],
            &["photo", "-x"],
            &["photo", "one", "two"],
            &["video"],
            &["video", "-1"],
            &["video", "one"],
            &["video", "1", "one", "two"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
