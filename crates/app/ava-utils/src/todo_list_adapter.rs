use au_core::{CrateAdapter, RealCtx};
use serde_json::Value;
use todo_list::{DueChange, Request, Response};

use crate::args::{time_ms, value};

pub struct TodoList;

impl CrateAdapter for TodoList {
    fn name(&self) -> &'static str {
        "todo-list"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../planning/todo-list/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("add", [title]) => Request::Add {
                    title: title.clone(),
                    due_ms: None,
                },
                ("add", [title, due]) => Request::Add {
                    title: title.clone(),
                    due_ms: Some(time_ms(due)?),
                },
                ("change", [uid, options @ ..]) => change(uid, options)?,
                ("tick", [uid]) => Request::Tick { uid: uid.clone() },
                ("due", [by]) => Request::Due {
                    by_ms: time_ms(by)?,
                },
                ("all", []) => Request::All,
                ("add" | "change" | "tick" | "due" | "all", _) => {
                    return Err(format!("wrong number of arguments for {command}"));
                }
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = todo_list::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

fn change(uid: &str, options: &[String]) -> Result<Request, String> {
    let mut title = None;
    let mut due = None;
    let mut done = None;
    let mut options = options.iter();
    while let Some(flag) = options.next() {
        match flag.as_str() {
            "--title" => {
                if title.replace(value(flag, &mut options)?.clone()).is_some() {
                    return Err("--title given twice".into());
                }
            }
            "--due" => {
                let at = time_ms(value(flag, &mut options)?)?;
                if due.replace(DueChange::Set(at)).is_some() {
                    return Err("give only one of --due and --no-due, once".into());
                }
            }
            "--no-due" => {
                if due.replace(DueChange::Clear).is_some() {
                    return Err("give only one of --due and --no-due, once".into());
                }
            }
            "--done" | "--not-done" => {
                if done.replace(flag == "--done").is_some() {
                    return Err("--done and --not-done may be given only once".into());
                }
            }
            other => return Err(format!("unknown option {other:?}")),
        }
    }
    if title.is_none() && due.is_none() && done.is_none() {
        return Err("change needs --title, --due, --no-due, --done, or --not-done".into());
    }
    Ok(Request::Change {
        uid: uid.to_string(),
        title,
        due: due.unwrap_or(DueChange::Keep),
        done,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        TodoList.parse_args(&list)
    }

    fn json(request: Request) -> Value {
        serde_json::to_value(request).unwrap()
    }

    #[test]
    fn parses_each_command() {
        assert_eq!(
            parse(&["add", "milk"]).unwrap(),
            json(Request::Add {
                title: "milk".into(),
                due_ms: None
            })
        );
        assert_eq!(
            parse(&["add", "milk", "1970-01-01T00:00:02Z"]).unwrap(),
            json(Request::Add {
                title: "milk".into(),
                due_ms: Some(2000)
            })
        );
        assert_eq!(
            parse(&["change", "u", "--title", "t", "--due", "5", "--done"]).unwrap(),
            json(Request::Change {
                uid: "u".into(),
                title: Some("t".into()),
                due: DueChange::Set(5),
                done: Some(true),
            })
        );
        assert_eq!(
            parse(&["change", "u", "--no-due", "--not-done"]).unwrap(),
            json(Request::Change {
                uid: "u".into(),
                title: None,
                due: DueChange::Clear,
                done: Some(false),
            })
        );
        assert_eq!(
            parse(&["tick", "u"]).unwrap(),
            json(Request::Tick { uid: "u".into() })
        );
        assert_eq!(
            parse(&["due", "7"]).unwrap(),
            json(Request::Due { by_ms: 7 })
        );
        assert_eq!(parse(&["all"]).unwrap(), json(Request::All));
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["add"]).is_err());
        assert!(parse(&["add", "a", "5", "6"]).is_err());
        assert!(parse(&["add", "a", "later"]).is_err());
        assert!(parse(&["change", "u"]).is_err());
        assert!(parse(&["change", "u", "--due"]).is_err());
        assert!(parse(&["change", "u", "--due", "5", "--no-due"]).is_err());
        assert!(parse(&["change", "u", "--done", "--not-done"]).is_err());
        assert!(parse(&["change", "u", "--title", "a", "--title", "b"]).is_err());
        assert!(parse(&["change", "u", "--x"]).is_err());
        assert!(parse(&["tick"]).is_err());
        assert!(parse(&["due"]).is_err());
        assert!(parse(&["all", "x"]).is_err());
    }
}
