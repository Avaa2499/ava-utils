use au_core::{CrateAdapter, RealCtx};
use media_converter::{ConvertOptions, Request, Response, Subtitles, TimeRange};
use serde_json::Value;

use crate::args::{count, path, value};

pub struct MediaConverter;

impl CrateAdapter for MediaConverter {
    fn name(&self) -> &'static str {
        "media-converter"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../media/media-converter/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let [command, rest @ ..] = args else {
            return Err("no command given".into());
        };
        let request = match (command.as_str(), rest) {
            ("convert", [input, output, flags @ ..]) => Request::Convert {
                input: path(input)?,
                output: output.clone(),
                options: convert_options(flags)?,
            },
            ("frame", [input, output]) => Request::Frame {
                input: path(input)?,
                output: output.clone(),
            },
            ("extract", [input, prefix]) => Request::Extract {
                input: path(input)?,
                prefix: prefix.clone(),
            },
            ("remove-ranges", [input, output, first, rest @ ..]) => Request::RemoveRanges {
                input: path(input)?,
                output: output.clone(),
                ranges: std::iter::once(first)
                    .chain(rest)
                    .map(|text| range(text))
                    .collect::<Result<_, _>>()?,
            },
            ("split", [input, output, first, rest @ ..]) => Request::Split {
                input: path(input)?,
                output: output.clone(),
                points_ms: std::iter::once(first)
                    .chain(rest)
                    .map(|text| count(text))
                    .collect::<Result<_, _>>()?,
            },
            ("convert" | "frame" | "extract" | "remove-ranges" | "split", _) => {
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
            media_converter::run(request, ctx).map_err(|error| error.to_string())?;
        serde_json::to_value(response).map_err(|error| error.to_string())
    }
}

fn range(text: &str) -> Result<TimeRange, String> {
    let (start, end) = text
        .split_once(':')
        .ok_or_else(|| "use START:END in milliseconds".to_string())?;
    Ok(TimeRange {
        start_ms: count(start)?,
        end_ms: count(end)?,
    })
}

fn convert_options(flags: &[String]) -> Result<ConvertOptions, String> {
    let mut options = ConvertOptions::default();
    let mut flags = flags.iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--size" if options.size.is_none() => {
                let size = value(flag, &mut flags)?;
                let (width, height) = size
                    .split_once('x')
                    .ok_or_else(|| "use WIDTHxHEIGHT for --size".to_string())?;
                options.size = Some((count(width)?, count(height)?));
            }
            "--clip" if options.clip.is_none() => {
                options.clip = Some(range(value(flag, &mut flags)?)?);
            }
            "--drop-metadata" if !options.drop_metadata => options.drop_metadata = true,
            "--volume-db" if options.volume_db.is_none() => {
                let db = value(flag, &mut flags)?;
                options.volume_db = Some(
                    db.parse::<f64>()
                        .ok()
                        .filter(|db| db.is_finite())
                        .ok_or_else(|| format!("{db:?} is not a finite dB value"))?,
                );
            }
            "--burn-in" | "--subtitles" if options.subtitles.is_none() => {
                let file = path(value(flag, &mut flags)?)?;
                options.subtitles = Some(if flag == "--burn-in" {
                    Subtitles::BurnIn(file)
                } else {
                    Subtitles::Track(file)
                });
            }
            "--burn-in" | "--subtitles" => return Err("give one subtitle option".into()),
            "--size" | "--clip" | "--drop-metadata" | "--volume-db" => {
                return Err(format!("{flag} given twice"));
            }
            _ => return Err(format!("unknown option {flag:?}")),
        }
    }
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &[&str]) -> Result<Value, String> {
        let args: Vec<_> = words.iter().map(|word| word.to_string()).collect();
        MediaConverter.parse_args(&args)
    }

    #[test]
    fn parses_all_commands_and_options() {
        let reply = parse(&[
            "convert",
            "video.mkv",
            "small.mp4",
            "--size",
            "320x240",
            "--clip",
            "12:5000",
            "--drop-metadata",
            "--volume-db",
            "-2.5",
            "--burn-in",
            "words.srt",
        ])
        .unwrap();
        let command = &reply["Convert"];
        assert_eq!(
            command["input"],
            path("video.mkv").unwrap().to_str().unwrap()
        );
        assert_eq!(command["output"], "small.mp4");
        assert_eq!(
            command["options"],
            serde_json::json!({
                "size": [320, 240], "clip": {"start_ms": 12, "end_ms": 5000}, "drop_metadata": true,
                "volume_db": -2.5, "subtitles": {"BurnIn": path("words.srt").unwrap()},
            })
        );
        let track = parse(&[
            "convert",
            "video.mkv",
            "out.mp4",
            "--subtitles",
            "words.srt",
        ])
        .unwrap();
        assert_eq!(
            track["Convert"]["options"]["subtitles"]["Track"],
            path("words.srt").unwrap().to_str().unwrap()
        );
        assert_eq!(
            parse(&["frame", "in.mkv", "still.png"]).unwrap()["Frame"]["output"],
            "still.png"
        );
        assert_eq!(
            parse(&["extract", "in.mkv", "parts"]).unwrap()["Extract"]["prefix"],
            "parts"
        );
        assert_eq!(
            parse(&["remove-ranges", "in.mkv", "out.mp4", "100:200"]).unwrap()["RemoveRanges"]["ranges"]
                [0]["end_ms"],
            200
        );
        assert_eq!(
            parse(&["split", "in.mkv", "out.mp4", "100", "200"]).unwrap()["Split"]["points_ms"],
            serde_json::json!([100, 200])
        );
    }

    #[test]
    fn rejects_bad_arguments() {
        for args in [
            &[][..],
            &["unknown"],
            &["frame", "in.mkv"],
            &["remove-ranges", "in.mkv", "out.mp4", "12"],
            &["split", "in.mkv", "out.mp4", "-1"],
            &["convert", "in.mkv", "out.mp4", "--unknown"],
            &["convert", "in.mkv", "out.mp4", "--volume-db", "NaN"],
            &["convert", "in.mkv", "out.mp4", "--size"],
            &[
                "convert",
                "in.mkv",
                "out.mp4",
                "--drop-metadata",
                "--drop-metadata",
            ],
            &[
                "convert",
                "in.mkv",
                "out.mp4",
                "--burn-in",
                "a.srt",
                "--subtitles",
                "b.srt",
            ],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
