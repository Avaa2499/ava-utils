use au_core::{CrateAdapter, RealCtx};
use notes::{Request, Response};
use serde_json::Value;

pub struct Notes;

impl CrateAdapter for Notes {
    fn name(&self) -> &'static str {
        "notes"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../planning/notes/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("create", [title, body]) => Request::Create {
                    title: title.clone(),
                    body: body.clone(),
                },
                ("change", [title, options @ ..]) => change(title, options)?,
                ("find-by-title", []) => Request::FindByTitle {
                    query: String::new(),
                },
                ("find-by-title", [query]) => Request::FindByTitle {
                    query: query.clone(),
                },
                ("delete", [title]) => Request::Delete {
                    title: title.clone(),
                },
                ("create" | "find-by-title" | "delete", _) => {
                    return Err(format!("wrong number of arguments for {command}"));
                }
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = notes::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

fn change(title: &str, options: &[String]) -> Result<Request, String> {
    let mut new_title = None;
    let mut new_body = None;
    let mut options = options.iter();
    while let Some(flag) = options.next() {
        let slot = match flag.as_str() {
            "--title" => &mut new_title,
            "--body" => &mut new_body,
            other => return Err(format!("unknown option {other:?}")),
        };
        let value = options
            .next()
            .ok_or_else(|| format!("{flag} needs a value"))?;
        if slot.replace(value.clone()).is_some() {
            return Err(format!("{flag} given twice"));
        }
    }
    if new_title.is_none() && new_body.is_none() {
        return Err("change needs --title, --body, or both".into());
    }
    Ok(Request::Change {
        title: title.to_string(),
        new_title,
        new_body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_each_command() {
        let n = Notes;
        assert!(n.parse_args(&args(&["create", "a", "b"])).is_ok());
        assert!(n.parse_args(&args(&["find-by-title"])).is_ok());
        assert!(n.parse_args(&args(&["find-by-title", "x"])).is_ok());
        assert!(n.parse_args(&args(&["delete", "a"])).is_ok());
        assert!(
            n.parse_args(&args(&["change", "a", "--title", "b", "--body", "c"]))
                .is_ok()
        );
    }

    #[test]
    fn bad_args_are_messages() {
        let n = Notes;
        assert!(n.parse_args(&args(&[])).is_err());
        assert!(n.parse_args(&args(&["create", "a"])).is_err());
        assert!(n.parse_args(&args(&["bogus"])).is_err());
        assert!(n.parse_args(&args(&["change", "a"])).is_err());
        assert!(n.parse_args(&args(&["change", "a", "--body"])).is_err());
        assert!(n.parse_args(&args(&["change", "a", "--x", "1"])).is_err());
    }
}
