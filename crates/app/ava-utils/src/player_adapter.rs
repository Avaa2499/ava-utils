use au_core::{CrateAdapter, RealCtx};
use player::{Captions, Request, Response};
use serde_json::Value;

use crate::args::{count, path};

pub struct Player;

impl CrateAdapter for Player {
    fn name(&self) -> &'static str {
        "player"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../media/player/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let (command, args) = args.split_first().ok_or("no command given")?;
        if command != "play" {
            return Err(format!("unknown command {command:?}"));
        }
        let [file, start_ms, options @ ..] = args else {
            return Err("play needs a file and a start time in milliseconds".into());
        };
        let captions = match options {
            [] => None,
            [flag, file] if flag == "--subtitles" => Some(Captions::Subtitles(path(file)?)),
            [flag, file] if flag == "--lyrics" => Some(Captions::Lyrics(path(file)?)),
            _ => return Err("expected --subtitles <file> or --lyrics <file>".into()),
        };
        serde_json::to_value(Request::Play {
            file: path(file)?,
            start_ms: count(start_ms)?,
            captions,
        })
        .map_err(|error| error.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request =
            serde_json::from_value(request).map_err(|error| error.to_string())?;
        let reply: Response = player::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(reply).map_err(|error| error.to_string())
    }

    fn over_time(&self, command: &str) -> bool {
        command == "play"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Value, String> {
        Player.parse_args(&args.iter().map(|arg| (*arg).into()).collect::<Vec<_>>())
    }

    #[test]
    fn parses_play_and_optional_captions() {
        let plain = parse(&["play", "video.mkv", "1234"]).unwrap();
        assert_eq!(
            plain["Play"]["file"],
            path("video.mkv").unwrap().to_str().unwrap()
        );
        assert_eq!(plain["Play"]["start_ms"], 1234);
        assert!(plain["Play"]["captions"].is_null());
        for (flag, kind) in [("--subtitles", "Subtitles"), ("--lyrics", "Lyrics")] {
            let reply = parse(&["play", "video.mkv", "0", flag, "text"]).unwrap();
            assert_eq!(
                reply["Play"]["captions"][kind],
                path("text").unwrap().to_str().unwrap()
            );
        }
        assert!(Player.over_time("play"));
    }

    #[test]
    fn rejects_bad_arguments() {
        for args in [
            &[][..],
            &["pause"],
            &["play", "file"],
            &["play", "file", "-1"],
            &["play", "file", "0", "--lyrics"],
            &["play", "file", "0", "--bad", "text"],
            &["play", "file", "0", "--lyrics", "one", "--subtitles", "two"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
