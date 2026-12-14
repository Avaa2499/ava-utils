use au_core::{CrateAdapter, RealCtx};
use audio_control::{Request, Response};
use serde_json::Value;

pub struct AudioControl;

impl CrateAdapter for AudioControl {
    fn name(&self) -> &'static str {
        "audio-control"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../media/audio-control/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("state", []) => Request::State,
                ("volume", [percent]) => Request::Volume {
                    percent: percent_of(percent)?,
                },
                ("mute" | "mic-mute", [state]) => {
                    let muted = match state.as_str() {
                        "on" => true,
                        "off" => false,
                        other => return Err(format!("{command} needs on or off, not {other:?}")),
                    };
                    if command == "mute" {
                        Request::Mute { muted }
                    } else {
                        Request::MicMute { muted }
                    }
                }
                ("output", [device]) => Request::Output {
                    device: device.clone(),
                },
                ("input", [device]) => Request::Input {
                    device: device.clone(),
                },
                ("state" | "volume" | "mute" | "mic-mute" | "output" | "input", _) => {
                    return Err(format!("wrong number of arguments for {command}"));
                }
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = audio_control::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

fn percent_of(text: &str) -> Result<u8, String> {
    text.strip_suffix('%')
        .unwrap_or(text)
        .parse()
        .map_err(|_| format!("{text:?} is not a whole number of percent"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        AudioControl.parse_args(&list)
    }

    fn json_of(request: Request) -> Value {
        serde_json::to_value(request).unwrap()
    }

    #[test]
    fn parses_each_command() {
        assert_eq!(parse(&["state"]).unwrap(), json_of(Request::State));
        assert_eq!(
            parse(&["volume", "45"]).unwrap(),
            json_of(Request::Volume { percent: 45 })
        );
        assert_eq!(
            parse(&["volume", "150%"]).unwrap(),
            json_of(Request::Volume { percent: 150 })
        );
        assert_eq!(
            parse(&["mute", "on"]).unwrap(),
            json_of(Request::Mute { muted: true })
        );
        assert_eq!(
            parse(&["mute", "off"]).unwrap(),
            json_of(Request::Mute { muted: false })
        );
        for (state, muted) in [("on", true), ("off", false)] {
            assert_eq!(
                parse(&["mic-mute", state]).unwrap(),
                json_of(Request::MicMute { muted })
            );
        }
        assert_eq!(
            parse(&["output", "headphones"]).unwrap(),
            json_of(Request::Output {
                device: "headphones".into()
            })
        );
        assert_eq!(
            parse(&["input", "Desk Mic"]).unwrap(),
            json_of(Request::Input {
                device: "Desk Mic".into()
            })
        );
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["state", "extra"]).is_err());
        assert!(parse(&["volume"]).is_err());
        assert!(parse(&["volume", "loud"]).is_err());
        assert!(parse(&["volume", "-5"]).is_err());
        assert!(parse(&["volume", "256"]).is_err());
        assert!(parse(&["volume", "1", "2"]).is_err());
        assert!(parse(&["mute"]).is_err());
        assert!(parse(&["mute", "toggle"]).is_err());
        assert!(parse(&["mic-mute"]).is_err());
        assert!(parse(&["mic-mute", "toggle"]).is_err());
        assert!(parse(&["output"]).is_err());
        assert!(parse(&["output", "a", "b"]).is_err());
        assert!(parse(&["input"]).is_err());
    }
}
