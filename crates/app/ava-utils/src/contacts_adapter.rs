use au_core::{CrateAdapter, RealCtx};
use contacts::{Request, Response};
use serde_json::Value;

use crate::args::value;

pub struct Contacts;

impl CrateAdapter for Contacts {
    fn name(&self) -> &'static str {
        "contacts"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../planning/contacts/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("list", []) => Request::List,
                ("find", [query]) => Request::Find {
                    query: query.clone(),
                },
                ("add", [name, options @ ..]) => {
                    let (new_name, emails, phones) = options_of(options, false)?;
                    if new_name.is_some() {
                        return Err("add takes the name as its first argument, not --name".into());
                    }
                    Request::Add {
                        name: name.clone(),
                        emails: emails.unwrap_or_default(),
                        phones: phones.unwrap_or_default(),
                    }
                }
                ("change", [uid, options @ ..]) => {
                    let (name, emails, phones) = options_of(options, true)?;
                    if name.is_none() && emails.is_none() && phones.is_none() {
                        return Err("change needs --name, --email, --phone, or a mix".into());
                    }
                    Request::Change {
                        uid: uid.clone(),
                        name,
                        emails,
                        phones,
                    }
                }
                ("delete", [uid]) => Request::Delete { uid: uid.clone() },
                ("list" | "find" | "add" | "change" | "delete", _) => {
                    return Err(format!("wrong number of arguments for {command}"));
                }
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = contacts::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

type Options = (Option<String>, Option<Vec<String>>, Option<Vec<String>>);

/// `--name <name>` (once, only if `allow_name`), `--email <email>`... and `--phone <phone>`...
fn options_of(options: &[String], allow_name: bool) -> Result<Options, String> {
    let mut name = None;
    let mut emails: Option<Vec<String>> = None;
    let mut phones: Option<Vec<String>> = None;
    let mut options = options.iter();
    while let Some(flag) = options.next() {
        match flag.as_str() {
            "--name" if allow_name => {
                if name.replace(value(flag, &mut options)?.clone()).is_some() {
                    return Err("--name given twice".into());
                }
            }
            "--email" => emails
                .get_or_insert_with(Vec::new)
                .push(value(flag, &mut options)?.clone()),
            "--phone" => phones
                .get_or_insert_with(Vec::new)
                .push(value(flag, &mut options)?.clone()),
            other => return Err(format!("unknown option {other:?}")),
        }
    }
    Ok((name, emails, phones))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        Contacts.parse_args(&list)
    }

    fn json(request: Request) -> Value {
        serde_json::to_value(request).unwrap()
    }

    #[test]
    fn parses_each_command() {
        assert_eq!(parse(&["list"]).unwrap(), json(Request::List));
        assert_eq!(
            parse(&["find", ""]).unwrap(),
            json(Request::Find { query: "".into() })
        );
        assert_eq!(
            parse(&["find", "ann"]).unwrap(),
            json(Request::Find {
                query: "ann".into()
            })
        );
        assert_eq!(
            parse(&[
                "add", "Ann", "--email", "a@x", "--email", "b@x", "--phone", "123"
            ])
            .unwrap(),
            json(Request::Add {
                name: "Ann".into(),
                emails: vec!["a@x".into(), "b@x".into()],
                phones: vec!["123".into()],
            })
        );
        assert_eq!(
            parse(&["add", "Ann"]).unwrap(),
            json(Request::Add {
                name: "Ann".into(),
                emails: vec![],
                phones: vec![],
            })
        );
        assert_eq!(
            parse(&["change", "u1", "--name", "B", "--email", "e"]).unwrap(),
            json(Request::Change {
                uid: "u1".into(),
                name: Some("B".into()),
                emails: Some(vec!["e".into()]),
                phones: None,
            })
        );
        assert_eq!(
            parse(&["delete", "u1"]).unwrap(),
            json(Request::Delete { uid: "u1".into() })
        );
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["list", "extra"]).is_err());
        assert!(parse(&["find"]).is_err());
        assert!(parse(&["find", "a", "b"]).is_err());
        assert!(parse(&["add"]).is_err());
        assert!(parse(&["add", "A", "--name", "B"]).is_err());
        assert!(parse(&["add", "A", "--email"]).is_err());
        assert!(parse(&["add", "A", "--fax", "1"]).is_err());
        assert!(parse(&["change", "u1"]).is_err());
        assert!(parse(&["change", "u1", "--name", "a", "--name", "b"]).is_err());
        assert!(parse(&["delete"]).is_err());
        assert!(parse(&["delete", "a", "b"]).is_err());
    }
}
