use au_core::{CrateAdapter, RealCtx};
use file_watcher::{Request, Response};
use serde_json::Value;

use crate::args::path;

pub struct FileWatcher;

impl CrateAdapter for FileWatcher {
    fn name(&self) -> &'static str {
        "file-watcher"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../files/file-watcher/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("watch", []) => return Err(format!("wrong number of arguments for {command}")),
                ("watch", folders) => Request::Watch {
                    folders: folders
                        .iter()
                        .map(|folder| path(folder))
                        .collect::<Result<_, _>>()?,
                },
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = file_watcher::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }

    fn over_time(&self, command: &str) -> bool {
        command == "watch"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        FileWatcher.parse_args(&list)
    }

    #[test]
    fn watch_takes_folders_as_absolute_paths() {
        let value = parse(&["watch", "/a", "b"]).unwrap();
        let folders = &value["Watch"]["folders"];
        assert_eq!(folders[0], "/a");
        assert!(folders[1].as_str().unwrap().starts_with('/'));
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["watch"]).is_err());
        assert!(parse(&["bogus"]).is_err());
    }

    #[test]
    fn only_watch_is_over_time() {
        assert!(FileWatcher.over_time("watch"));
    }
}
