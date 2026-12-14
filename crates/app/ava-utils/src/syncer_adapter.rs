use au_core::{CrateAdapter, RealCtx};
use serde_json::Value;
use syncer::{Request, Response};

pub struct Syncer;

impl CrateAdapter for Syncer {
    fn name(&self) -> &'static str {
        "syncer"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../files/syncer/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("list", []) => Request::List,
                ("status", []) => Request::Status { folder: None },
                ("status", [folder]) => Request::Status {
                    folder: Some(folder.clone()),
                },
                ("conflicts", []) => Request::Conflicts { folder: None },
                ("conflicts", [folder]) => Request::Conflicts {
                    folder: Some(folder.clone()),
                },
                ("add-folder", [id, path, options @ ..]) => add_folder(id, path, options)?,
                ("remove-folder", [id]) => Request::RemoveFolder { id: id.clone() },
                ("add-device", [id, name]) => Request::AddDevice {
                    id: id.clone(),
                    name: name.clone(),
                },
                ("remove-device", [id]) => Request::RemoveDevice { id: id.clone() },
                ("share", [folder, device]) => Request::Share {
                    folder: folder.clone(),
                    device: device.clone(),
                },
                ("unshare", [folder, device]) => Request::Unshare {
                    folder: folder.clone(),
                    device: device.clone(),
                },
                (
                    "list" | "status" | "conflicts" | "add-folder" | "remove-folder" | "add-device"
                    | "remove-device" | "share" | "unshare",
                    _,
                ) => {
                    return Err(format!("wrong number of arguments for {command}"));
                }
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = syncer::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

fn add_folder(id: &str, path: &str, options: &[String]) -> Result<Request, String> {
    let mut label = None;
    let mut extra_devices = Vec::new();
    let mut options = options.iter();
    while let Some(flag) = options.next() {
        let value = options
            .next()
            .ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--label" => {
                if label.replace(value.clone()).is_some() {
                    return Err("--label given twice".into());
                }
            }
            "--device" => extra_devices.push(value.clone()),
            other => return Err(format!("unknown option {other:?}")),
        }
    }
    Ok(Request::AddFolder {
        id: id.into(),
        path: path.into(),
        label,
        devices: extra_devices,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        Syncer.parse_args(&list)
    }

    fn value(request: Request) -> Value {
        serde_json::to_value(request).unwrap()
    }

    #[test]
    fn parses_each_command() {
        assert_eq!(parse(&["list"]).unwrap(), value(Request::List));
        assert_eq!(
            parse(&["status"]).unwrap(),
            value(Request::Status { folder: None })
        );
        assert_eq!(
            parse(&["status", "docs"]).unwrap(),
            value(Request::Status {
                folder: Some("docs".into())
            })
        );
        assert_eq!(
            parse(&["conflicts"]).unwrap(),
            value(Request::Conflicts { folder: None })
        );
        assert_eq!(
            parse(&["conflicts", "docs"]).unwrap(),
            value(Request::Conflicts {
                folder: Some("docs".into())
            })
        );
        assert_eq!(
            parse(&["add-folder", "docs", "/srv/docs"]).unwrap(),
            value(Request::AddFolder {
                id: "docs".into(),
                path: "/srv/docs".into(),
                label: None,
                devices: vec![],
            })
        );
        assert_eq!(
            parse(&[
                "add-folder",
                "docs",
                "/srv/docs",
                "--label",
                "Docs",
                "--device",
                "A",
                "--device",
                "B"
            ])
            .unwrap(),
            value(Request::AddFolder {
                id: "docs".into(),
                path: "/srv/docs".into(),
                label: Some("Docs".into()),
                devices: vec!["A".into(), "B".into()],
            })
        );
        assert_eq!(
            parse(&["remove-folder", "docs"]).unwrap(),
            value(Request::RemoveFolder { id: "docs".into() })
        );
        assert_eq!(
            parse(&["add-device", "p56ioi7m--zjnu2", "phone"]).unwrap(),
            value(Request::AddDevice {
                id: "p56ioi7m--zjnu2".into(),
                name: "phone".into()
            })
        );
        assert_eq!(
            parse(&["remove-device", "D"]).unwrap(),
            value(Request::RemoveDevice { id: "D".into() })
        );
        assert_eq!(
            parse(&["share", "docs", "D"]).unwrap(),
            value(Request::Share {
                folder: "docs".into(),
                device: "D".into()
            })
        );
        assert_eq!(
            parse(&["unshare", "docs", "D"]).unwrap(),
            value(Request::Unshare {
                folder: "docs".into(),
                device: "D".into()
            })
        );
    }

    #[test]
    fn bad_args_are_messages() {
        for args in [
            &[][..],
            &["bogus"],
            &["list", "x"],
            &["status", "a", "b"],
            &["conflicts", "a", "b"],
            &["add-folder"],
            &["add-folder", "a"],
            &["add-folder", "a", "/b", "--label"],
            &["add-folder", "a", "/b", "--label", "x", "--label", "y"],
            &["add-folder", "a", "/b", "--bogus", "x"],
            &["remove-folder"],
            &["add-device", "D"],
            &["remove-device"],
            &["share", "a"],
            &["unshare", "a"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
