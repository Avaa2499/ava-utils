use au_core::{CrateAdapter, RealCtx};
use serde_json::Value;
use trash_lister::{Request, Response};

pub struct TrashLister;

impl CrateAdapter for TrashLister {
    fn name(&self) -> &'static str {
        "trash-lister"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../files/trash-lister/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("list", []) => Request::List,
                ("list", _) => return Err("list takes no arguments".into()),
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = trash_lister::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        TrashLister.parse_args(&list)
    }

    #[test]
    fn list_takes_nothing() {
        assert_eq!(
            parse(&["list"]).unwrap(),
            serde_json::to_value(Request::List).unwrap()
        );
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["list", "now"]).is_err());
    }
}
