use au_core::{CrateAdapter, RealCtx};
use git_reader::{Request, Response, ResultData};
use serde_json::{Value, json};

use crate::args::{count, path, time_ms, value};

pub struct GitReader;

impl CrateAdapter for GitReader {
    fn name(&self) -> &'static str {
        "git-reader"
    }

    fn manifest(&self) -> &'static str {
        include_str!("../../../files/git-reader/manifest.toml")
    }

    fn parse_args(&self, args: &[String]) -> Result<Value, String> {
        let request = match args {
            [] => return Err("no command given".into()),
            [command, rest @ ..] => match (command.as_str(), rest) {
                ("commits", [repo, options @ ..]) => commits(repo, options)?,
                ("branches", [repo]) => Request::Branches { repo: path(repo)? },
                ("changes", [repo]) => Request::Changes { repo: path(repo)? },
                ("summary", [repo, options @ ..]) => summary(repo, options)?,
                ("commits" | "branches" | "changes" | "summary", _) => {
                    return Err(format!("wrong number of arguments for {command}"));
                }
                _ => return Err(format!("unknown command {command:?}")),
            },
        };
        serde_json::to_value(request).map_err(|e| e.to_string())
    }

    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let response = git_reader::run(request, ctx).map_err(|e| e.to_string())?;
        Ok(reply(&response))
    }
}

fn commits(repo: &str, options: &[String]) -> Result<Request, String> {
    let mut start = None;
    let mut since = None;
    let mut until = None;
    let mut limit = None;
    let mut files = false;
    let mut options = options.iter();
    while let Some(flag) = options.next() {
        let twice = match flag.as_str() {
            "--start" => start.replace(value(flag, &mut options)?.clone()).is_some(),
            "--since" => since
                .replace(time_ms(value(flag, &mut options)?)?)
                .is_some(),
            "--until" => until
                .replace(time_ms(value(flag, &mut options)?)?)
                .is_some(),
            "--limit" => limit.replace(count(value(flag, &mut options)?)?).is_some(),
            "--files" => std::mem::replace(&mut files, true),
            other => return Err(format!("unknown option {other:?}")),
        };
        if twice {
            return Err(format!("{flag} given twice"));
        }
    }
    Ok(Request::Commits {
        repo: path(repo)?,
        start,
        since,
        until,
        limit,
        files,
    })
}

fn summary(repo: &str, options: &[String]) -> Result<Request, String> {
    let mut since = None;
    let mut until = None;
    let mut options = options.iter();
    while let Some(flag) = options.next() {
        let slot = match flag.as_str() {
            "--since" => &mut since,
            "--until" => &mut until,
            other => return Err(format!("unknown option {other:?}")),
        };
        if slot.replace(time_ms(value(flag, &mut options)?)?).is_some() {
            return Err(format!("{flag} given twice"));
        }
    }
    Ok(Request::Summary {
        repo: path(repo)?,
        since,
        until,
    })
}

/// The reply as JSON. Git names are raw bytes, shown as text with bad bytes replaced; the
/// per-file counts are a list because JSON object keys must be text.
fn reply(response: &Response) -> Value {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let result = match &response.result {
        ResultData::Commits(commits) => json!({ "Commits": commits.iter().map(|c| json!({
            "id": c.id,
            "parents": c.parents,
            "author_name": text(&c.author_name),
            "author_email": text(&c.author_email),
            "committed_ms": c.committed_ms,
            "message": text(&c.message),
            "files": c.files.as_ref().map(|f| f.iter().map(|p| text(p)).collect::<Vec<_>>()),
        })).collect::<Vec<_>>() }),
        ResultData::Branches(branches) => json!({ "Branches": branches.iter().map(|b| json!({
            "name": text(&b.name),
            "target": b.target,
            "kind": b.kind,
            "current": b.current,
            "upstream": b.upstream.as_deref().map(text),
            "ahead_behind": b.ahead_behind.as_ref().map(|a| json!({ "ahead": a.ahead, "behind": a.behind })),
        })).collect::<Vec<_>>() }),
        ResultData::Changes(changes) => json!({ "Changes": changes.iter().map(|c| json!({
            "path": text(&c.path),
            "location": c.location,
            "kind": c.kind,
        })).collect::<Vec<_>>() }),
        ResultData::Summary(summary) => json!({ "Summary": {
            "total": summary.total,
            "by_day": summary.by_day,
            "by_file": summary.by_file.iter()
                .map(|(p, n)| json!({ "path": text(p), "count": n }))
                .collect::<Vec<_>>(),
        } }),
    };
    json!({ "result": result, "warnings": response.warnings })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Value, String> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        GitReader.parse_args(&list)
    }

    fn json_of(request: Request) -> Value {
        serde_json::to_value(request).unwrap()
    }

    #[test]
    fn parses_each_command() {
        assert_eq!(
            parse(&["commits", "/r"]).unwrap(),
            json_of(Request::Commits {
                repo: "/r".into(),
                start: None,
                since: None,
                until: None,
                limit: None,
                files: false,
            })
        );
        assert_eq!(
            parse(&[
                "commits",
                "/r",
                "--start",
                "main",
                "--since",
                "1000",
                "--until",
                "1970-01-01T00:00:02Z",
                "--limit",
                "5",
                "--files"
            ])
            .unwrap(),
            json_of(Request::Commits {
                repo: "/r".into(),
                start: Some("main".into()),
                since: Some(1000),
                until: Some(2000),
                limit: Some(5),
                files: true,
            })
        );
        assert_eq!(
            parse(&["branches", "/r"]).unwrap(),
            json_of(Request::Branches { repo: "/r".into() })
        );
        assert_eq!(
            parse(&["changes", "/r"]).unwrap(),
            json_of(Request::Changes { repo: "/r".into() })
        );
        assert_eq!(
            parse(&["summary", "/r", "--since", "1", "--until", "2"]).unwrap(),
            json_of(Request::Summary {
                repo: "/r".into(),
                since: Some(1),
                until: Some(2),
            })
        );
        assert!(parse(&["summary", "/r"]).is_ok());
    }

    #[test]
    fn bad_args_are_messages() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
        assert!(parse(&["commits"]).is_err());
        assert!(parse(&["commits", "/r", "--limit", "many"]).is_err());
        assert!(parse(&["commits", "/r", "--limit"]).is_err());
        assert!(parse(&["commits", "/r", "--files", "--files"]).is_err());
        assert!(parse(&["commits", "/r", "--since", "soon"]).is_err());
        assert!(parse(&["commits", "/r", "--bogus"]).is_err());
        assert!(parse(&["branches"]).is_err());
        assert!(parse(&["branches", "/r", "/s"]).is_err());
        assert!(parse(&["changes"]).is_err());
        assert!(parse(&["summary", "/r", "--start", "x"]).is_err());
        assert!(parse(&["summary", "/r", "--since", "1", "--since", "2"]).is_err());
    }
}
