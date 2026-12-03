//! Search a SearXNG instance and return untrusted result text.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::time::{Duration, SystemTime};
use ureq::{Agent, http::Uri};

const DEFAULT_SEARCH_URL: &str = "http://127.0.0.1:8080/search";
const MAX_REPLY_BYTES: usize = 1024 * 1024;

#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Search { words: String },
}

/// Display data from the search service. All result fields are untrusted.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResult {
    pub title: String,
    pub link: String,
    pub snippet: String,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub results: Vec<SearchResult>,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub enum Error {
    EmptyQuery,
    InvalidSearchUrl,
    Stopped,
    Io(io::Error),
    Http(Box<ureq::Error>),
    Status(u16),
    ReplyTooLarge,
    Json(serde_json::Error),
    MissingResults,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyQuery => f.write_str("search words are empty"),
            Self::InvalidSearchUrl => f.write_str("invalid search_url setting"),
            Self::Stopped => f.write_str("search stopped"),
            Self::Io(error) => error.fmt(f),
            Self::Http(error) => error.fmt(f),
            Self::Status(code) => write!(f, "search service returned HTTP {code}"),
            Self::ReplyTooLarge => f.write_str("search response exceeds 1 MiB"),
            Self::Json(error) => write!(f, "invalid search response JSON: {error}"),
            Self::MissingResults => f.write_str("search response has no results array"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Http(error) => Some(error.as_ref()),
            Self::Json(error) => Some(error),
            _ => None,
        }
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let mut response = Response::default();
    clean_temp_files(ctx, &mut response)?;

    let Request::Search { words } = request;
    let words = words.trim();
    if words.is_empty() {
        return Err(Error::EmptyQuery);
    }

    let url = ctx
        .setting("search_url")
        .unwrap_or_else(|| DEFAULT_SEARCH_URL.into());
    let endpoint = web_uri(&url)
        .filter(|_| !url.contains(['?', '#']))
        .ok_or(Error::InvalidSearchUrl)?;

    let body = fetch(endpoint, words, ctx)?;
    let reply: Value = serde_json::from_slice(&body).map_err(Error::Json)?;
    let results = reply["results"].as_array().ok_or(Error::MissingResults)?;
    for (index, item) in results.iter().enumerate() {
        check_stopping(ctx)?;
        if let Some(result) = parse_result(item) {
            response.results.push(result);
        } else {
            warn(
                ctx,
                &mut response,
                format!("Skipped invalid result {}", index + 1),
            );
        }
        ctx.progress();
    }
    Ok(response)
}

fn web_uri(value: &str) -> Option<Uri> {
    let uri: Uri = value.parse().ok()?;
    let authority = uri.authority()?;
    let host = uri.host()?;
    if host.is_empty()
        || authority.as_str().contains('@')
        || (authority.as_str() != host && uri.port_u16().is_none())
        || !matches!(uri.scheme_str(), Some("http" | "https"))
    {
        return None;
    }
    Some(uri)
}

fn parse_result(item: &Value) -> Option<SearchResult> {
    let title = item["title"]
        .as_str()
        .filter(|title| !title.trim().is_empty())?;
    let link = item["url"].as_str()?;
    web_uri(link)?;
    let snippet = match &item["content"] {
        Value::Null => "",
        Value::String(text) => text,
        _ => return None,
    };
    Some(SearchResult {
        title: title.into(),
        link: link.into(),
        snippet: snippet.into(),
    })
}

fn check_stopping(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    Ok(())
}

fn fetch(endpoint: Uri, words: &str, ctx: &mut dyn Ctx<Response>) -> Result<Vec<u8>, Error> {
    check_stopping(ctx)?;
    let agent: Agent = Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .max_redirects(0)
        .http_status_as_error(false)
        .proxy(None)
        .build()
        .into();
    let reply = agent
        .get(endpoint)
        .query("q", words)
        .query("format", "json")
        .header("Accept", "application/json")
        .call()
        .map_err(|error| Error::Http(Box::new(error)))?;
    if !reply.status().is_success() {
        return Err(Error::Status(reply.status().as_u16()));
    }
    ctx.progress();
    let mut reader = reply.into_body().into_reader();
    let mut bytes = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        check_stopping(ctx)?;
        let read = reader.read(&mut chunk).map_err(Error::Io)?;
        if read == 0 {
            check_stopping(ctx)?;
            return Ok(bytes);
        }
        if bytes.len() + read > MAX_REPLY_BYTES {
            return Err(Error::ReplyTooLarge);
        }
        bytes.extend_from_slice(&chunk[..read]);
        ctx.progress();
    }
}

fn warn(ctx: &mut dyn Ctx<Response>, response: &mut Response, message: String) {
    ctx.log(Level::Yellow, &message);
    response.warnings.push(message);
}

fn clean_temp_files(ctx: &mut dyn Ctx<Response>, response: &mut Response) -> Result<(), Error> {
    let now = SystemTime::now();
    for entry in fs::read_dir(ctx.data_dir()).map_err(Error::Io)? {
        check_stopping(ctx)?;
        ctx.progress();
        let result = entry.and_then(|entry| {
            let name = entry.file_name();
            let is_temp = name
                .to_str()
                .and_then(|name| name.strip_prefix('.'))
                .and_then(|name| name.split_once(".tmp-"))
                .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
            if !is_temp || !entry.file_type()?.is_file() {
                return Ok(());
            }
            if now
                .duration_since(entry.metadata()?.modified()?)
                .is_ok_and(|age| age > Duration::from_secs(3600))
            {
                match fs::remove_file(entry.path()) {
                    Ok(()) => ctx.log(Level::Info, &format!("Removed old temp file {name:?}")),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        });
        if let Err(error) = result {
            warn(ctx, response, format!("Could not clean temp file: {error}"));
        }
    }
    Ok(())
}
