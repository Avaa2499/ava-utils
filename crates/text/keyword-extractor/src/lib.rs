//! Extract weighted labels from text without changing or storing it.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io;
use std::time::{Duration, SystemTime};

mod model;
#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Extract {
        text: String,
        #[serde(default)]
        use_model: bool,
    },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Label {
    pub label: String,
    /// Relative importance from 0 to 1.
    pub weight: f64,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub words: Vec<Label>,
    pub topics: Vec<Label>,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    Stopped,
    ModelRequest(ureq::Error),
    ModelRead(io::Error),
    InvalidModelReply,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::Stopped => f.write_str("keyword extraction stopped"),
            Self::ModelRequest(error) => write!(f, "local model request failed: {error}"),
            Self::ModelRead(error) => write!(f, "could not read local model reply: {error}"),
            Self::InvalidModelReply => {
                f.write_str("local model did not return valid weighted labels")
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ModelRequest(error) => Some(error),
            Self::ModelRead(error) => Some(error),
            _ => None,
        }
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let warnings = clean_temps(ctx)?;
    let Request::Extract { text, use_model } = request;
    let settings = if use_model {
        Some(model::Settings::read(ctx)?)
    } else {
        None
    };
    check_stopping(ctx)?;
    let (words, topics) = if text.trim().is_empty() {
        ctx.progress();
        (Vec::new(), Vec::new())
    } else if let Some(settings) = settings {
        model::extract(&text, settings, ctx)?
    } else {
        statistics(&text, ctx)?
    };
    Ok(Response {
        words,
        topics,
        warnings,
    })
}

fn check_stopping(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    Ok(())
}

fn statistics(text: &str, ctx: &mut dyn Ctx<Response>) -> Result<(Vec<Label>, Vec<Label>), Error> {
    let mut words = HashMap::new();
    let mut topics = HashMap::new();
    for sentence in text.split(['.', '!', '?', ';', '\n']) {
        let mut previous = None;
        for token in sentence.split(|ch: char| !ch.is_alphanumeric()) {
            check_stopping(ctx)?;
            ctx.progress();
            if token.is_empty() {
                continue;
            }
            let word = token.to_lowercase();
            if word.chars().count() < 2 || STOP_WORDS.contains(&word.as_str()) {
                previous = None;
                continue;
            }
            if let Some(previous) = previous {
                *topics.entry(format!("{previous} {word}")).or_insert(0) += 1;
            }
            *words.entry(word.clone()).or_insert(0) += 1;
            previous = Some(word);
        }
    }
    Ok((rank(words, 1), rank(topics, 2)))
}

const STOP_WORDS: &[&str] = &[
    "an", "and", "are", "as", "at", "be", "been", "but", "by", "can", "did", "do", "for", "from",
    "had", "has", "have", "how", "if", "in", "is", "it", "its", "may", "of", "on", "or", "our",
    "so", "that", "the", "their", "them", "then", "there", "these", "they", "this", "to", "too",
    "us", "was", "we", "were", "what", "when", "where", "which", "who", "will", "with", "you",
    "your",
];

const LABEL_LIMIT: usize = 20;

fn rank(counts: HashMap<String, u64>, minimum: u64) -> Vec<Label> {
    let mut counts: Vec<_> = counts
        .into_iter()
        .filter(|(_, count)| *count >= minimum)
        .collect();
    counts.sort_unstable_by(|(a, ac), (b, bc)| bc.cmp(ac).then_with(|| a.cmp(b)));
    let Some((_, highest)) = counts.first() else {
        return Vec::new();
    };
    let highest = *highest as f64;
    counts
        .into_iter()
        .take(LABEL_LIMIT)
        .map(|(label, count)| Label {
            label,
            weight: count as f64 / highest,
        })
        .collect()
}

fn clean_temps(ctx: &mut dyn Ctx<Response>) -> Result<Vec<String>, Error> {
    let mut warnings = Vec::new();
    let entries = match fs::read_dir(ctx.data_dir()) {
        Ok(entries) => entries,
        Err(error) => {
            warn(
                ctx,
                &mut warnings,
                format!("Cannot scan data folder: {error}"),
            );
            return Ok(warnings);
        }
    };
    let now = SystemTime::now();
    for entry in entries {
        check_stopping(ctx)?;
        ctx.progress();
        let result = entry.and_then(|entry| {
            let name = entry.file_name();
            let Some((name_part, id)) = name
                .to_str()
                .and_then(|name| name.strip_prefix('.'))
                .and_then(|name| name.split_once(".tmp-"))
            else {
                return Ok(None);
            };
            if name_part.is_empty() || id.is_empty() || !entry.file_type()?.is_file() {
                return Ok(None);
            }
            let modified = entry.metadata()?.modified()?;
            if now
                .duration_since(modified)
                .is_ok_and(|age| age > Duration::from_secs(3_600))
            {
                match fs::remove_file(entry.path()) {
                    Ok(()) => return Ok(Some(name)),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
            Ok(None)
        });
        match result {
            Ok(Some(name)) => ctx.log(Level::Info, &format!("Removed old temp file {name:?}")),
            Ok(None) => {}
            Err(error) => warn(
                ctx,
                &mut warnings,
                format!("Cannot clean temp file: {error}"),
            ),
        }
    }
    warnings.sort_unstable();
    Ok(warnings)
}

fn warn(ctx: &mut dyn Ctx<Response>, warnings: &mut Vec<String>, message: String) {
    ctx.log(Level::Yellow, &message);
    warnings.push(message);
}
