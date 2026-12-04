//! Find possible secrets without returning their full values.

use au_core::{Ctx, Level};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Cursor};
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

#[cfg(test)]
mod tests;

#[derive(PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Scan { input: Input },
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
pub enum Input {
    Text(String),
    File(PathBuf),
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    GitHub,
    OpenAi,
    AwsAccessKey,
    Slack,
    Stripe,
    Npm,
    Jwt,
    Password,
    ApiKey,
    Token,
    HighEntropy,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub kind: Kind,
    /// One-based line number.
    pub line: u64,
    /// One-based Unicode scalar position on that line.
    pub column: u64,
    pub prefix: String,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub findings: Vec<Finding>,
    pub warnings: Vec<String>,
    pub stopped: bool,
}

#[derive(Debug)]
pub enum Error {
    Cleanup(io::Error),
    Pattern(regex::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cleanup(error) => write!(f, "cannot clean secret-finder data folder: {error}"),
            Self::Pattern(error) => write!(f, "cannot compile secret patterns: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Cleanup(error) => Some(error),
            Self::Pattern(error) => Some(error),
        }
    }
}

// Match a whole assignment before its value can be found as a separate token.
static CANDIDATES: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"(?i:\b[A-Z0-9_.-]*?(?:(?<password>password|passwd|pwd)|(?<key>api[_-]?key|access[_-]?key|client[_-]?secret)|(?<token>token|secret)))["']?[ \t]*[:=][ \t]*"#,
        r#"(?:"(?<double>(?:[^"\\]|\\.)*)"|'(?<single>(?:[^'\\]|\\.)*)'|(?<bare>[^\s"'#,;\]}]+))"#,
        r#"|(?<candidate>[A-Za-z0-9_+/-]+(?:\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+)?)"#,
    ))
});

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    clean_temps(ctx).map_err(Error::Cleanup)?;
    let mut response = Response::default();
    if ctx.stopping() {
        response.stopped = true;
        return Ok(response);
    }

    let patterns = CANDIDATES
        .as_ref()
        .map_err(|error| Error::Pattern(error.clone()))?;
    let Request::Scan { input } = request;
    match input {
        Input::Text(text) => scan(Cursor::new(text), patterns, &mut response, ctx),
        Input::File(path) => {
            let file = fs::metadata(&path).and_then(|metadata| {
                if metadata.is_file() {
                    File::open(&path)
                } else {
                    Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "expected a regular file",
                    ))
                }
            });
            ctx.progress();
            match file {
                Ok(file) => scan(BufReader::new(file), patterns, &mut response, ctx),
                Err(error) => warn(
                    &mut response,
                    ctx,
                    format!("Cannot open input file: {error}"),
                ),
            }
        }
    }
    Ok(response)
}

fn clean_temps(ctx: &mut dyn Ctx<Response>) -> io::Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(ctx.data_dir())? {
        let entry = entry?;
        let name = entry.file_name();
        let is_temp = name
            .to_str()
            .and_then(|name| name.strip_prefix('.'))
            .and_then(|name| name.split_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
        if !is_temp || !entry.file_type()?.is_file() {
            continue;
        }
        if now
            .duration_since(entry.metadata()?.modified()?)
            .is_ok_and(|age| age > Duration::from_secs(3600))
        {
            match fs::remove_file(entry.path()) {
                Ok(()) => ctx.log(Level::Info, "Removed old temp file"),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

fn scan(
    mut reader: impl BufRead,
    patterns: &Regex,
    response: &mut Response,
    ctx: &mut dyn Ctx<Response>,
) {
    let mut bytes = Vec::new();
    for line_number in 1u64.. {
        if ctx.stopping() {
            response.stopped = true;
            return;
        }
        bytes.clear();
        match reader.read_until(b'\n', &mut bytes) {
            Ok(0) => return,
            Ok(_) => {}
            Err(error) => {
                warn(
                    response,
                    ctx,
                    format!("Cannot read input at line {line_number}: {error}"),
                );
                return;
            }
        }
        ctx.progress();
        let Ok(line) = std::str::from_utf8(&bytes) else {
            warn(
                response,
                ctx,
                format!("Skipped invalid UTF-8 at line {line_number}"),
            );
            continue;
        };
        let mut end = 0;
        let mut column = 1;
        for captures in patterns.captures_iter(line.trim_end_matches(['\r', '\n'])) {
            if ctx.stopping() {
                response.stopped = true;
                return;
            }
            let value = ["double", "single", "bare", "candidate"]
                .into_iter()
                .find_map(|name| captures.name(name));
            let Some(value) = value.filter(|value| !value.is_empty()) else {
                continue;
            };

            let text = value.as_str();
            let kind = known(text).or_else(|| {
                if captures.name("password").is_some() {
                    Some(Kind::Password)
                } else if captures.name("key").is_some() {
                    Some(Kind::ApiKey)
                } else if captures.name("token").is_some() {
                    Some(Kind::Token)
                } else if high_entropy(text.as_bytes()) {
                    Some(Kind::HighEntropy)
                } else {
                    None
                }
            });
            if let Some(kind) = kind {
                column += line[end..value.start()].chars().count() as u64;
                end = value.start();
                // Hide short values entirely. Never show a full value.
                let prefix = if text.chars().nth(7).is_some() {
                    text.chars().take(4).collect()
                } else {
                    String::new()
                };
                response.findings.push(Finding {
                    kind,
                    line: line_number,
                    column,
                    prefix,
                });
            }
        }
    }
}

fn warn(response: &mut Response, ctx: &mut dyn Ctx<Response>, message: String) {
    ctx.log(Level::Yellow, &message);
    response.warnings.push(message);
}

fn known(text: &str) -> Option<Kind> {
    for (prefixes, kind, min, exact, valid) in [
        (
            &["ghp_", "gho_", "ghu_", "ghs_", "ghr_"][..],
            Kind::GitHub,
            36,
            true,
            ascii_alnum as fn(u8) -> bool,
        ),
        (&["github_pat_"][..], Kind::GitHub, 60, false, url_safe),
        (
            &["sk-proj-", "sk-svcacct-", "sk-"][..],
            Kind::OpenAi,
            20,
            false,
            url_safe,
        ),
        (
            &["AKIA", "ASIA"][..],
            Kind::AwsAccessKey,
            16,
            true,
            upper_alnum,
        ),
        (
            &["xoxb-", "xoxp-", "xoxa-", "xoxr-", "xoxs-"][..],
            Kind::Slack,
            10,
            false,
            url_safe,
        ),
        (
            &["sk_live_", "rk_live_", "sk_test_", "rk_test_"][..],
            Kind::Stripe,
            16,
            false,
            ascii_alnum,
        ),
        (&["npm_"][..], Kind::Npm, 36, true, ascii_alnum),
    ] {
        if let Some(body) = prefixes.iter().find_map(|prefix| text.strip_prefix(prefix))
            && body.len() >= min
            && (!exact || body.len() == min)
            && body.bytes().all(valid)
        {
            return Some(kind);
        }
    }

    if text.starts_with("eyJ")
        && let [header, payload, signature] = text.split('.').collect::<Vec<_>>().as_slice()
        && [header, payload, signature]
            .iter()
            .all(|part| part.len() >= 4 && part.bytes().all(url_safe))
    {
        return Some(Kind::Jwt);
    }
    None
}

fn ascii_alnum(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
}

fn url_safe(byte: u8) -> bool {
    ascii_alnum(byte) || matches!(byte, b'-' | b'_')
}

fn upper_alnum(byte: u8) -> bool {
    byte.is_ascii_uppercase() || byte.is_ascii_digit()
}

fn high_entropy(bytes: &[u8]) -> bool {
    if bytes.len() < 20 {
        return false;
    }
    let mut counts = [0u64; 256];
    for &byte in bytes {
        counts[usize::from(byte)] += 1;
    }
    let length = bytes.len() as f64;
    let entropy: f64 = counts
        .into_iter()
        .filter(|&count| count != 0)
        .map(|count| {
            let probability = count as f64 / length;
            -probability * probability.log2()
        })
        .sum();
    entropy >= 3.8
}
