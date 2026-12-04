//! Read facts from invoice text with a local model and check them against the source.

use std::fmt;
use std::fs;
use std::io;
use std::time::{Duration, SystemTime};

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};

mod model;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Read { text: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    /// One-based line number in the extracted text.
    pub line: u64,
    /// Exact quote from that line.
    pub quote: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fact<T> {
    pub value: T,
    pub source: Source,
}

/// Amounts use the receipt's decimal scale. For example, 12.34 uses scale 2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Amount {
    pub units: i64,
    pub scale: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub description: Fact<String>,
    pub amount: Fact<Amount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub total: Option<Fact<Amount>>,
    /// Midnight UTC on the document date, in milliseconds since the Unix epoch.
    pub date_ms: Option<Fact<i64>>,
    pub sender: Option<Fact<String>>,
    pub vat: Option<Fact<Amount>>,
    pub items: Vec<Item>,
    pub unsure: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub enum Error {
    EmptyText,
    Setting(&'static str),
    Io(io::Error),
    Model(String),
    Stopped,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyText => write!(f, "invoice text is empty"),
            Self::Setting(name) => write!(f, "invalid setting {name}"),
            Self::Io(error) => write!(f, "invoice reader I/O: {error}"),
            Self::Model(error) => write!(f, "local model: {error}"),
            Self::Stopped => write!(f, "invoice reading stopped"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    clean_temps(ctx)?;
    let Request::Read { text } = request;
    if text.trim().is_empty() {
        return Err(Error::EmptyText);
    }

    let settings = model::Settings::read(ctx)?;
    let extracted = model::read(settings, &text, ctx)?;
    let lines: Vec<_> = text.lines().collect();
    let mut reading = Reading {
        lines: &lines,
        ctx,
        warnings: Vec::new(),
    };
    reading.finish(extracted)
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
        if is_temp
            && entry.file_type()?.is_file()
            && now
                .duration_since(entry.metadata()?.modified()?)
                .is_ok_and(|age| age > Duration::from_secs(3_600))
        {
            match fs::remove_file(entry.path()) {
                Ok(()) => ctx.log(Level::Info, &format!("Removed old temp file {name:?}")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            ctx.progress();
        }
    }
    Ok(())
}

struct Reading<'a> {
    lines: &'a [&'a str],
    ctx: &'a mut dyn Ctx<Response>,
    warnings: Vec<String>,
}

impl Reading<'_> {
    fn warn(&mut self, message: String) {
        self.ctx.log(Level::Yellow, &message);
        self.warnings.push(message);
    }

    fn fact<T, U>(
        &mut self,
        name: &str,
        fact: Option<Fact<T>>,
        convert: impl FnOnce(T, &str) -> Option<U>,
    ) -> Option<Fact<U>> {
        let Some(Fact { value, source }) = fact else {
            self.warn(format!("Missing {name}"));
            return None;
        };
        let line = source
            .line
            .checked_sub(1)
            .and_then(|i| self.lines.get(i as usize));
        if source.quote.trim().is_empty() || !line.is_some_and(|line| line.contains(&source.quote))
        {
            self.warn(format!(
                "No matching source for {name} on line {}",
                source.line
            ));
            return None;
        }
        let Some(value) = convert(value, &source.quote) else {
            self.warn(format!("Invalid {name} on line {}", source.line));
            return None;
        };
        Some(Fact { value, source })
    }

    fn finish(&mut self, extracted: model::Extraction) -> Result<Response, Error> {
        let total = self.fact("total", extracted.total, check_amount);
        let vat = extracted
            .vat
            .and_then(|vat| self.fact("VAT", Some(vat), check_amount));
        let sender = self.fact("sender", extracted.sender, check_literal);
        let date_ms = self.fact("date", extracted.date, |value, _| {
            let date = chrono::NaiveDate::parse_from_str(&value, "%Y-%m-%d").ok()?;
            if !(1..=9999).contains(&chrono::Datelike::year(&date)) {
                return None;
            }
            Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis())
        });
        let mut items = Vec::new();
        if extracted.items.is_empty() {
            self.warn("Missing items".into());
        }
        for (index, item) in extracted.items.into_iter().enumerate() {
            if self.ctx.stopping() {
                return Err(Error::Stopped);
            }
            let description = self.fact(
                &format!("item {} description", index + 1),
                item.description,
                check_literal,
            );
            let amount = self.fact(
                &format!("item {} amount", index + 1),
                item.amount,
                check_amount,
            );
            if let (Some(description), Some(amount)) = (description, amount) {
                items.push(Item {
                    description,
                    amount,
                });
            }
            self.ctx.progress();
        }
        if let Some(total) = &total
            && !items.is_empty()
            && !reconciles(&total.value, vat.as_ref().map(|vat| &vat.value), &items)
        {
            self.warn("Item amounts do not add up to the total, with or without VAT".into());
        }

        Ok(Response {
            total,
            date_ms,
            sender,
            vat,
            items,
            unsure: !self.warnings.is_empty(),
            warnings: std::mem::take(&mut self.warnings),
        })
    }
}

fn check_literal(value: String, quote: &str) -> Option<String> {
    (!value.trim().is_empty() && quote.contains(&value)).then_some(value)
}

fn check_amount(value: Amount, quote: &str) -> Option<Amount> {
    if value.scale > 9 {
        return None;
    }
    let quote = quote.trim();
    let (negative, digits) =
        if let Some(digits) = quote.strip_prefix('-').or_else(|| quote.strip_prefix('−')) {
            (true, digits)
        } else if let Some(digits) = quote
            .strip_prefix('(')
            .and_then(|quote| quote.strip_suffix(')'))
        {
            (true, digits)
        } else {
            (false, quote.strip_prefix('+').unwrap_or(quote))
        };
    let (whole, fraction) = if value.scale == 0 {
        (digits, "")
    } else {
        digits.rsplit_once(['.', ','])?
    };
    // Keep decimal places exact. Grouping separators may differ by locale.
    if fraction.len() != usize::from(value.scale)
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        || !whole.chars().all(|ch| {
            ch.is_ascii_digit()
                || matches!(ch, '.' | ',' | ' ' | '\u{a0}' | '\u{202f}' | '\'' | '’')
        })
    {
        return None;
    }
    let digits: String = whole
        .chars()
        .filter(char::is_ascii_digit)
        .chain(fraction.chars())
        .collect();
    let magnitude: i128 = digits.parse().ok()?;
    let units = if negative { -magnitude } else { magnitude };
    (units == i128::from(value.units)).then_some(value)
}

fn reconciles(total: &Amount, vat: Option<&Amount>, items: &[Item]) -> bool {
    let scale = items
        .iter()
        .map(|item| item.amount.value.scale)
        .chain(vat.map(|vat| vat.scale))
        .fold(total.scale, u8::max);
    let units =
        |amount: &Amount| i128::from(amount.units) * 10_i128.pow(u32::from(scale - amount.scale));
    let sum: i128 = items.iter().map(|item| units(&item.amount.value)).sum();
    sum == units(total) || vat.is_some_and(|vat| sum + units(vat) == units(total))
}
