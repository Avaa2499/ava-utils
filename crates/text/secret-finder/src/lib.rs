//! Find possible secrets without returning their full values.

use au_core::{Ctx, Level};
use regex::{Regex, RegexSet};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Cursor};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{LazyLock, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

#[cfg(test)]
mod tests;

const GITLEAKS_TOML: &str = include_str!("../rules/gitleaks.toml");

/// Rule ids whose Go RE2 pattern the Rust regex crate cannot compile.
#[cfg_attr(not(test), allow(dead_code))]
const UNCOMPILABLE_RULES: &[&str] = &[];

static RULES: OnceLock<Rules> = OnceLock::new();

fn rules() -> &'static Rules {
    RULES.get_or_init(Rules::load)
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Scan { input: Input },
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
pub enum Input {
    Text(String),
    File(PathBuf),
}

/// What a finding is: a gitleaks rule id, or one of the generic kinds.
pub type Kind = String;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub kind: Kind,
    /// One-based line number.
    pub line: u64,
    /// One-based Unicode scalar position on that line.
    pub column: u64,
    pub prefix: String,
}

/// How exposed the scanned file is.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exposure {
    /// Group or others can read the file.
    pub readable_by_others: bool,
    /// An ancestor folder contains `.git`.
    pub in_git_repo: bool,
    /// `git ls-files --error-unmatch` said yes or no; `None` when git is missing or times out.
    pub tracked_by_git: Option<bool>,
    /// The sync service whose folder contains the file, if any.
    pub synced_folder: Option<String>,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub findings: Vec<Finding>,
    pub warnings: Vec<String>,
    pub stopped: bool,
    #[serde(default)]
    pub exposure: Exposure,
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
        Input::Text(text) => scan(Cursor::new(text), None, patterns, &mut response, ctx),
        Input::File(path) => {
            let opened = fs::metadata(&path).and_then(|metadata| {
                if metadata.is_file() {
                    File::open(&path).map(|file| (file, metadata))
                } else {
                    Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "expected a regular file",
                    ))
                }
            });
            ctx.progress();
            match opened {
                Ok((file, metadata)) => {
                    response.exposure = exposure(&path, &metadata, ctx);
                    scan(
                        BufReader::new(file),
                        Some(&path),
                        patterns,
                        &mut response,
                        ctx,
                    );
                }
                Err(error) => warn(
                    &mut response,
                    ctx,
                    format!("Cannot open input file: {error}"),
                ),
            }
        }
    }
    response
        .findings
        .sort_by_key(|finding| (finding.line, finding.column));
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
    path: Option<&Path>,
    patterns: &Regex,
    response: &mut Response,
    ctx: &mut dyn Ctx<Response>,
) {
    let mut text = String::new();
    for line_number in 1u64.. {
        if ctx.stopping() {
            response.stopped = true;
            return;
        }
        let mut bytes = Vec::new();
        match reader.read_until(b'\n', &mut bytes) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) => {
                warn(
                    response,
                    ctx,
                    format!("Cannot read input at line {line_number}: {error}"),
                );
                break;
            }
        }
        ctx.progress();
        match std::str::from_utf8(&bytes) {
            Ok(line) => text.push_str(line),
            Err(_) => {
                warn(
                    response,
                    ctx,
                    format!("Skipped invalid UTF-8 at line {line_number}"),
                );
                if bytes.ends_with(b"\n") {
                    text.push('\n');
                }
            }
        }
    }
    if response.stopped {
        return;
    }

    let path_text = path.map(|path| path.to_string_lossy().replace('\\', "/"));
    let claimed = scan_rules(&text, path_text.as_deref(), response, ctx);
    if response.stopped {
        return;
    }
    scan_generic(&text, &claimed, patterns, response, ctx);
}

fn scan_rules(
    text: &str,
    path: Option<&str>,
    response: &mut Response,
    ctx: &mut dyn Ctx<Response>,
) -> Vec<(usize, usize)> {
    let rules = rules();
    let mut claimed = Vec::new();
    let keyword_hits = rules.keyword_set.as_ref().map(|set| set.matches(text));
    let path_allowed = path.is_some_and(|path| {
        rules
            .global
            .paths
            .iter()
            .any(|pattern| pattern.is_match(path))
    });

    if !path_allowed {
        for rule in &rules.rules {
            if ctx.stopping() {
                response.stopped = true;
                break;
            }
            if rule
                .path
                .as_ref()
                .is_some_and(|pattern| !path.is_some_and(|path| pattern.is_match(path)))
            {
                continue;
            }
            if let Some(index) = rule.keyword_index {
                let Some(hits) = &keyword_hits else {
                    continue;
                };
                if !hits.matched(index) {
                    continue;
                }
            }
            for captures in rule.regex.captures_iter(text) {
                if ctx.stopping() {
                    response.stopped = true;
                    break;
                }
                let Some((start, end)) = rule.secret(&captures) else {
                    continue;
                };
                let secret = &text[start..end];
                if rule
                    .entropy
                    .is_some_and(|minimum| entropy(secret.as_bytes()) < minimum)
                {
                    continue;
                }
                let full = &captures[0];
                let line = line_at(text, start);
                if rule
                    .allowlists
                    .iter()
                    .any(|allowlist| allowlist.allows(secret, full, line, path))
                {
                    continue;
                }
                if rules.global.allows(secret, full, line, path) {
                    continue;
                }
                if rule.id == "generic-api-key"
                    && claimed.iter().any(|&(claimed_start, claimed_end)| {
                        start < claimed_end && claimed_start < end
                    })
                {
                    continue;
                }
                push_finding(response, &rule.id, text, start, end);
                claimed.push((start, end));
            }
        }

        for rule in &rules.path_rules {
            if let Some(path) = path
                && rule.path.is_match(path)
            {
                response.findings.push(Finding {
                    kind: rule.id.clone(),
                    line: 1,
                    column: 1,
                    prefix: String::new(),
                });
            }
        }
    }
    claimed
}

fn scan_generic(
    text: &str,
    claimed: &[(usize, usize)],
    patterns: &Regex,
    response: &mut Response,
    ctx: &mut dyn Ctx<Response>,
) {
    let mut line_start = 0;
    let mut line_number = 1u64;
    for segment in text.split_inclusive('\n') {
        if ctx.stopping() {
            response.stopped = true;
            return;
        }
        let line = segment.trim_end_matches(['\r', '\n']);
        for captures in patterns.captures_iter(line) {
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
            let start = line_start + value.start();
            let end = line_start + value.end();
            if claimed
                .iter()
                .any(|&(claimed_start, claimed_end)| start < claimed_end && claimed_start < end)
            {
                continue;
            }

            let secret = value.as_str();
            let kind = if captures.name("password").is_some() {
                Some("password")
            } else if captures.name("key").is_some() {
                Some("api-key")
            } else if captures.name("token").is_some() {
                Some("token")
            } else if high_entropy(secret.as_bytes()) {
                Some("high-entropy")
            } else {
                None
            };
            if let Some(kind) = kind {
                response.findings.push(Finding {
                    kind: kind.into(),
                    line: line_number,
                    column: line[..value.start()].chars().count() as u64 + 1,
                    prefix: mask(secret),
                });
            }
        }
        line_start += segment.len();
        line_number += 1;
    }
}

fn push_finding(response: &mut Response, kind: &str, text: &str, start: usize, end: usize) {
    let (line, column) = position(text, start);
    response.findings.push(Finding {
        kind: kind.into(),
        line,
        column,
        prefix: mask(&text[start..end]),
    });
}

fn position(text: &str, offset: usize) -> (u64, u64) {
    let before = &text[..offset];
    let line = before.bytes().filter(|&byte| byte == b'\n').count() as u64 + 1;
    let line_start = before.rfind('\n').map(|index| index + 1).unwrap_or(0);
    let column = text[line_start..offset].chars().count() as u64 + 1;
    (line, column)
}

fn line_at(text: &str, offset: usize) -> &str {
    let start = text[..offset]
        .rfind('\n')
        .map(|index| index + 1)
        .unwrap_or(0);
    let end = text[offset..]
        .find('\n')
        .map(|index| offset + index)
        .unwrap_or(text.len());
    text[start..end].trim_end_matches('\r')
}

// Hide short values entirely. Never show a full value.
fn mask(value: &str) -> String {
    if value.chars().nth(7).is_some() {
        value.chars().take(4).collect()
    } else {
        String::new()
    }
}

fn warn(response: &mut Response, ctx: &mut dyn Ctx<Response>, message: String) {
    ctx.log(Level::Yellow, &message);
    response.warnings.push(message);
}

fn high_entropy(bytes: &[u8]) -> bool {
    bytes.len() >= 20 && entropy(bytes) >= 3.8
}

fn entropy(bytes: &[u8]) -> f64 {
    let mut counts = [0u64; 256];
    for &byte in bytes {
        counts[usize::from(byte)] += 1;
    }
    let length = bytes.len() as f64;
    counts
        .into_iter()
        .filter(|&count| count != 0)
        .map(|count| {
            let probability = count as f64 / length;
            -probability * probability.log2()
        })
        .sum()
}

#[derive(Deserialize)]
struct Config {
    #[serde(default)]
    allowlist: AllowlistConfig,
    #[serde(default)]
    rules: Vec<RuleConfig>,
}

#[derive(Deserialize, Default)]
struct AllowlistConfig {
    #[serde(default)]
    condition: Option<String>,
    #[serde(default, rename = "regexTarget")]
    regex_target: Option<String>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    regexes: Vec<String>,
    #[serde(default)]
    stopwords: Vec<String>,
}

#[derive(Deserialize)]
struct RuleConfig {
    id: String,
    #[serde(default)]
    regex: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default)]
    entropy: Option<f64>,
    #[serde(default, rename = "secretGroup")]
    secret_group: Option<usize>,
    #[serde(default)]
    allowlists: Vec<AllowlistConfig>,
}

struct Rules {
    rules: Vec<Rule>,
    path_rules: Vec<PathRule>,
    global: CompiledAllowlist,
    keyword_set: Option<RegexSet>,
    #[cfg_attr(not(test), allow(dead_code))]
    failed: Vec<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    allowlist_failed: Vec<String>,
}

struct Rule {
    id: String,
    regex: Regex,
    path: Option<Regex>,
    keyword_index: Option<usize>,
    entropy: Option<f64>,
    secret_group: Option<usize>,
    allowlists: Vec<CompiledAllowlist>,
}

impl Rule {
    fn secret(&self, captures: &regex::Captures<'_>) -> Option<(usize, usize)> {
        if let Some(group) = self.secret_group {
            let found = captures.get(group)?;
            return (!found.is_empty()).then(|| (found.start(), found.end()));
        }
        if let Some(found) = (1..captures.len())
            .find_map(|group| captures.get(group).filter(|found| !found.is_empty()))
        {
            return Some((found.start(), found.end()));
        }
        let whole = captures.get(0)?;
        (!whole.is_empty()).then(|| (whole.start(), whole.end()))
    }
}

struct PathRule {
    id: String,
    path: Regex,
}

#[derive(Clone, Copy)]
enum Target {
    Secret,
    Match,
    Line,
}

struct CompiledAllowlist {
    regexes: Vec<Regex>,
    paths: Vec<Regex>,
    stopwords: Vec<String>,
    condition_and: bool,
    target: Target,
}

impl CompiledAllowlist {
    fn allows(&self, secret: &str, full: &str, line: &str, path: Option<&str>) -> bool {
        let target = match self.target {
            Target::Secret => secret,
            Target::Match => full,
            Target::Line => line,
        };
        let mut criteria: Vec<bool> = self
            .regexes
            .iter()
            .map(|pattern| pattern.is_match(target))
            .collect();
        criteria.extend(
            self.paths
                .iter()
                .map(|pattern| path.is_some_and(|path| pattern.is_match(path))),
        );
        let stopword = self
            .stopwords
            .iter()
            .any(|word| contains_ignore_case(secret, word));
        if self.condition_and {
            let has_criteria = !criteria.is_empty() || !self.stopwords.is_empty();
            has_criteria
                && criteria.iter().all(|&matched| matched)
                && (self.stopwords.is_empty() || stopword)
        } else {
            criteria.iter().any(|&matched| matched) || stopword
        }
    }
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

impl Rules {
    fn load() -> Self {
        let config: Config = toml::from_str(GITLEAKS_TOML).expect("bundled gitleaks rules parse");
        let mut allowlist_failed = Vec::new();
        let global = compile_allowlist("global", &config.allowlist, &mut allowlist_failed);
        let mut rules = Vec::new();
        let mut path_rules = Vec::new();
        let mut failed = Vec::new();
        let mut keyword_patterns = Vec::new();

        for config in config.rules {
            let id = config.id;
            let allowlists: Vec<_> = config
                .allowlists
                .iter()
                .map(|allowlist| compile_allowlist(&id, allowlist, &mut allowlist_failed))
                .collect();
            let path = match config.path.as_deref() {
                Some(pattern) => match compile(pattern) {
                    Ok(path) => Some(path),
                    Err(_) => {
                        failed.push(id);
                        continue;
                    }
                },
                None => None,
            };
            let Some(pattern) = config.regex.as_deref() else {
                if let Some(path) = path {
                    path_rules.push(PathRule { id, path });
                }
                continue;
            };
            let regex = match compile(pattern) {
                Ok(regex) => regex,
                Err(_) => {
                    failed.push(id);
                    continue;
                }
            };
            let keyword_index = if config.keywords.is_empty() {
                None
            } else {
                let alternatives: Vec<_> = config
                    .keywords
                    .iter()
                    .map(|keyword| regex::escape(keyword))
                    .collect();
                let index = keyword_patterns.len();
                keyword_patterns.push(format!("(?i)(?:{})", alternatives.join("|")));
                Some(index)
            };
            rules.push(Rule {
                id,
                regex,
                path,
                keyword_index,
                entropy: config.entropy,
                secret_group: config.secret_group,
                allowlists,
            });
        }

        // Let the specific rules claim a span before the catch-all one.
        rules.sort_by_key(|rule| rule.id == "generic-api-key");
        let keyword_set = RegexSet::new(&keyword_patterns).ok();
        if keyword_set.is_none() {
            for rule in &mut rules {
                rule.keyword_index = None;
            }
        }
        failed.sort();
        failed.dedup();
        allowlist_failed.sort();
        allowlist_failed.dedup();
        Self {
            rules,
            path_rules,
            global,
            keyword_set,
            failed,
            allowlist_failed,
        }
    }
}

fn compile_allowlist(
    id: &str,
    config: &AllowlistConfig,
    failed: &mut Vec<String>,
) -> CompiledAllowlist {
    let mut regexes = Vec::new();
    for pattern in &config.regexes {
        match compile(pattern) {
            Ok(regex) => regexes.push(regex),
            Err(_) => failed.push(id.into()),
        }
    }
    let mut paths = Vec::new();
    for pattern in &config.paths {
        match compile(pattern) {
            Ok(regex) => paths.push(regex),
            Err(_) => failed.push(id.into()),
        }
    }
    CompiledAllowlist {
        regexes,
        paths,
        stopwords: config.stopwords.clone(),
        condition_and: config.condition.as_deref() == Some("AND"),
        target: match config.regex_target.as_deref() {
            Some("match") => Target::Match,
            Some("line") => Target::Line,
            _ => Target::Secret,
        },
    }
}

/// Translate the few Go RE2 constructs Rust's regex crate spells differently.
///
/// Go's `\w` is ASCII, so inside a class it becomes `0-9A-Za-z_` and outside it
/// becomes `[0-9A-Za-z_]`. A `{` that does not start a `{n}`/`{n,}`/`{n,m}`
/// quantifier is a literal in Go but an error in Rust, so it is escaped.
/// `\Q...\E` quoting becomes escaped literals.
fn translate(pattern: &str) -> Cow<'_, str> {
    if !pattern.contains("\\Q") && !pattern.contains("\\w") && !pattern.contains('{') {
        return Cow::Borrowed(pattern);
    }
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    let mut in_class = false;
    while index < chars.len() {
        let character = chars[index];
        match character {
            '\\' => {
                if let Some(&next) = chars.get(index + 1) {
                    match next {
                        'w' => out.push_str(if in_class {
                            "0-9A-Za-z_"
                        } else {
                            "[0-9A-Za-z_]"
                        }),
                        'Q' => {
                            index += 2;
                            let mut quoted = String::new();
                            while let Some(&next) = chars.get(index) {
                                if next == '\\' && chars.get(index + 1) == Some(&'E') {
                                    index += 2;
                                    break;
                                }
                                quoted.push(next);
                                index += 1;
                            }
                            out.push_str(&regex::escape(&quoted));
                            continue;
                        }
                        _ => {
                            out.push('\\');
                            out.push(next);
                        }
                    }
                    index += 2;
                } else {
                    out.push('\\');
                    index += 1;
                }
            }
            '[' => {
                in_class = true;
                out.push(character);
                index += 1;
            }
            ']' => {
                in_class = false;
                out.push(character);
                index += 1;
            }
            '{' if !in_class => {
                if is_quantifier(&chars, index) {
                    out.push('{');
                } else {
                    out.push_str("\\{");
                }
                index += 1;
            }
            _ => {
                out.push(character);
                index += 1;
            }
        }
    }
    Cow::Owned(out)
}

fn is_quantifier(chars: &[char], start: usize) -> bool {
    let mut index = start + 1;
    let digits = index;
    while chars.get(index).is_some_and(char::is_ascii_digit) {
        index += 1;
    }
    if index == digits {
        return false;
    }
    if chars.get(index) == Some(&',') {
        index += 1;
        while chars.get(index).is_some_and(char::is_ascii_digit) {
            index += 1;
        }
    }
    chars.get(index) == Some(&'}')
}

fn compile(pattern: &str) -> Result<Regex, regex::Error> {
    match Regex::new(pattern) {
        Ok(regex) => Ok(regex),
        Err(error) => {
            let translated = translate(pattern);
            if translated.as_ref() == pattern {
                Err(error)
            } else {
                Regex::new(&translated)
            }
        }
    }
}

fn exposure(path: &Path, metadata: &fs::Metadata, ctx: &mut dyn Ctx<Response>) -> Exposure {
    let absolute = fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|dir| dir.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    });
    let repo = git_repo(&absolute);
    Exposure {
        readable_by_others: metadata.permissions().mode() & 0o044 != 0,
        in_git_repo: repo.is_some(),
        tracked_by_git: repo
            .as_deref()
            .and_then(|repo| tracked_by_git(repo, &absolute, ctx)),
        synced_folder: synced_folder(&absolute),
    }
}

fn git_repo(path: &Path) -> Option<PathBuf> {
    let start = path.parent()?;
    start
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

fn tracked_by_git(repo: &Path, file: &Path, ctx: &mut dyn Ctx<Response>) -> Option<bool> {
    let relative = file.strip_prefix(repo).unwrap_or(file);
    // The scanned repo's own config must not make git run anything.
    let mut child = Command::new("git")
        .args(["-c", "core.fsmonitor=false", "-C"])
        .arg(repo)
        .args(["ls-files", "--error-unmatch", "--"])
        .arg(relative)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status.success()),
            Ok(None) => {
                if Instant::now() >= deadline || ctx.stopping() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn synced_folder(path: &Path) -> Option<String> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let start = path.parent()?;
    for dir in start.ancestors() {
        if dir.join(".stfolder").exists() {
            return Some("Syncthing".into());
        }
        if dir.join(".nextcloudsync.log").exists() {
            return Some("Nextcloud".into());
        }
        if dir.join(".owncloudsync.log").exists() {
            return Some("ownCloud".into());
        }
        if has_sync_database(dir) {
            return Some("Nextcloud".into());
        }
        if dir.join(".dropbox").exists() {
            return Some("Dropbox".into());
        }
        let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name.eq_ignore_ascii_case("Dropbox")
            && home.as_deref().is_none_or(|home| dir.starts_with(home))
        {
            return Some("Dropbox".into());
        }
        if name.eq_ignore_ascii_case("OneDrive") {
            return Some("OneDrive".into());
        }
        if name.eq_ignore_ascii_case("Google Drive") || name.eq_ignore_ascii_case("GoogleDrive") {
            return Some("Google Drive".into());
        }
    }
    None
}

fn has_sync_database(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        name.starts_with(".sync_") && name.ends_with(".db")
    })
}
