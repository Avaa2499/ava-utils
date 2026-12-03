use au_core::{CrateAdapter, RealCtx};
use file_finder::{Filters, Request, Response};
use serde_json::Value;

use crate::args::{count, path, time_ms};

pub struct FileFinder;

impl CrateAdapter for FileFinder {
    fn name(&self) -> &'static str {
        "file-finder"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../files/file-finder/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("find", [folder, filters @ ..]) => Request::Find {
                    folder: path(folder)?,
                    filters: filters_of(filters)?,
                },
                ("find", _) => return Err("wrong number of arguments for find".into()),
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response: Response = file_finder::run(request, ctx).map_err(|e| e.to_string())?;
        serde_json::to_value(response).map_err(|e| e.to_string())
    }
}

fn filters_of(args: &[String]) -> Result<Filters, String> {
    let mut filters = Filters::default();
    let mut args = args.iter();
    while let Some(word) = args.next() {
        let mut next = || args.next().ok_or_else(|| format!("{word} needs a value"));
        let seen = match word.as_str() {
            "name" => filters.name.replace(next()?.clone()).is_some(),
            "min-size" => filters.min_size.replace(count(next()?)?).is_some(),
            "max-size" => filters.max_size.replace(count(next()?)?).is_some(),
            "modified-after" => filters
                .modified_after_ms
                .replace(time_ms(next()?)?)
                .is_some(),
            "modified-before" => filters
                .modified_before_ms
                .replace(time_ms(next()?)?)
                .is_some(),
            "empty" => std::mem::replace(&mut filters.empty, true),
            "broken-link" => std::mem::replace(&mut filters.broken_link, true),
            "odd-permissions" => std::mem::replace(&mut filters.odd_permissions, true),
            "unportable-name" => std::mem::replace(&mut filters.unportable_name, true),
            other => return Err(format!("unknown filter {other:?}")),
        };
        if seen {
            return Err(format!("{word} given twice"));
        }
    }
    Ok(filters)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        FileFinder.parse_args(&list)
    }

    #[test]
    fn find_with_no_filters() {
        let want = Request::Find {
            folder: "/tmp".into(),
            filters: Filters::default(),
        };
        assert_eq!(
            parse(&["find", "/tmp"]).unwrap(),
            serde_json::to_value(want).unwrap()
        );
    }

    #[test]
    fn find_with_every_filter() {
        let want = Request::Find {
            folder: "/tmp".into(),
            filters: Filters {
                name: Some("*.rs".into()),
                min_size: Some(1),
                max_size: Some(9),
                modified_after_ms: Some(1000),
                modified_before_ms: Some(2000),
                empty: true,
                broken_link: true,
                odd_permissions: true,
                unportable_name: true,
            },
        };
        let got = parse(&[
            "find",
            "/tmp",
            "name",
            "*.rs",
            "min-size",
            "1",
            "max-size",
            "9",
            "modified-after",
            "1000",
            "modified-before",
            "1970-01-01T00:00:02Z",
            "empty",
            "broken-link",
            "odd-permissions",
            "unportable-name",
        ])
        .unwrap();
        assert_eq!(got, serde_json::to_value(want).unwrap());
    }

    #[test]
    fn relative_folder_becomes_absolute() {
        let got = parse(&["find", "x"]).unwrap();
        let folder = got["Find"]["folder"].as_str().unwrap();
        assert!(
            folder.starts_with('/') && folder.ends_with("/x"),
            "{folder}"
        );
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["find"]).is_err());
        assert!(parse(&["find", "/tmp", "name"]).is_err());
        assert!(parse(&["find", "/tmp", "min-size", "big"]).is_err());
        assert!(parse(&["find", "/tmp", "min-size", "-1"]).is_err());
        assert!(parse(&["find", "/tmp", "modified-after", "yesterday"]).is_err());
        assert!(parse(&["find", "/tmp", "empty", "empty"]).is_err());
        assert!(parse(&["find", "/tmp", "name", "a", "name", "b"]).is_err());
        assert!(parse(&["find", "/tmp", "--empty"]).is_err());
    }
}
