use crate::LogLine;
use jiff::{ZonedDateTime, civil::DateTime, tz::AmbiguousOffset};
use serde_json::Value;

fn field(text: &str) -> Option<(&str, &str)> {
    let (first, rest) = text.split_once(char::is_whitespace)?;
    Some((first, rest.trim_start()))
}

fn iso(time: &str) -> Option<i64> {
    let (date, mut offset) = time.split_at_checked(19)?;
    // Keep RFC 3339's required separators and two-digit time fields.
    let bytes = date.as_bytes();
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let mut fraction_ms = 0;
    if let Some(fraction) = offset.strip_prefix(['.', ',']) {
        let len = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if len == 0 {
            return None;
        }
        for (digit, place) in fraction.bytes().take(len).zip([100, 10, 1]) {
            fraction_ms += i64::from(digit - b'0') * place;
        }
        offset = &fraction[len..];
    }
    let offset_ms = match offset.as_bytes() {
        [b'Z' | b'z'] => 0,
        _ => {
            let (sign, digits) = if let Some(digits) = offset.strip_prefix('+') {
                (1, digits)
            } else {
                (-1, offset.strip_prefix(['-', '−'])?)
            };
            let [
                h1 @ b'0'..=b'2',
                h2 @ b'0'..=b'9',
                b':',
                m1 @ b'0'..=b'5',
                m2 @ b'0'..=b'9',
            ] = *digits.as_bytes()
            else {
                return None;
            };
            let hours = (h1 - b'0') * 10 + (h2 - b'0');
            if hours > 23 {
                return None;
            }
            let minutes = (m1 - b'0') * 10 + (m2 - b'0');
            sign * (i64::from(hours) * 60 + i64::from(minutes)) * 60_000
        }
    };
    // Civil arithmetic keeps the full RFC 3339 year range at every offset.
    let stamp = date.parse::<DateTime>().ok()?;
    let epoch = jiff::civil::date(1970, 1, 1).at(0, 0, 0, 0);
    // Jiff clamps second 60 to 59. Preserve its Unix millisecond value.
    let leap_ms = if date.ends_with(":60") { 1000 } else { 0 };
    let since_epoch_ms = i64::try_from(stamp.duration_since(epoch).as_millis()).ok()?;
    Some(since_epoch_ms - offset_ms + fraction_ms + leap_ms)
}

fn program(value: &str) -> Option<String> {
    (!matches!(value, "" | "-")).then(|| value.into())
}

fn tagged(body: &str) -> (Option<String>, &str) {
    if let Some((tag, message)) = body.split_once(':')
        && !tag.contains(char::is_whitespace)
    {
        let name = tag
            .strip_suffix(']')
            .and_then(|tag| tag.rsplit_once('['))
            .filter(|(_, pid)| !pid.is_empty() && pid.bytes().all(|byte| byte.is_ascii_digit()))
            .map_or(tag, |(name, _)| name);
        return (program(name), message.strip_prefix(' ').unwrap_or(message));
    }
    (None, body)
}

fn facility_prefix(text: &str) -> Option<(u8, &str)> {
    let (priority, rest) = text.strip_prefix('<')?.split_once('>')?;
    let priority = priority.parse::<u8>().ok().filter(|&value| value <= 191)?;
    Some((priority % 8, rest))
}

fn legacy_time(time: &str, reference: &ZonedDateTime) -> Option<i64> {
    // A file's modification time supplies the year for yearless syslog.
    // Older records in the same file can be from the preceding December.
    [reference.year(), reference.year() - 1]
        .into_iter()
        .find_map(|year| {
            let date = DateTime::strptime("%Y %b %e %T", format!("{year:04} {time}")).ok()?;
            let date = reference.time_zone().to_ambiguous_timestamp(date);
            if matches!(date.offset(), AmbiguousOffset::Gap { .. }) {
                return None;
            }
            let stamp = date.earlier().ok()?;
            let leap_ms = if time.ends_with(":60") { 1000 } else { 0 };
            let time_ms = stamp.as_millisecond() + leap_ms;
            (time_ms <= reference.timestamp().as_millisecond()).then_some(time_ms)
        })
}

pub(super) fn file(text: &str, reference: &ZonedDateTime) -> Option<LogLine> {
    let prefix = facility_prefix(text);
    let (priority, text) = prefix.map_or((None, text), |(priority, rest)| (Some(priority), rest));
    if priority.is_some()
        && let Some((version, rest)) = field(text)
        && version == "1"
    {
        return rfc5424(rest, priority);
    }
    let (stamp, rest) = field(text)?;
    let (time_ms, body) = if let Some(time_ms) = iso(stamp) {
        (time_ms, rest)
    } else {
        let stamp = text.get(..15)?;
        let body = text.get(15..)?.strip_prefix(' ')?.trim_start();
        (legacy_time(stamp, reference)?, body)
    };
    let (mut program, mut message) = tagged(body);
    if program.is_none()
        && let Some((_, rest)) = field(body)
    {
        (program, message) = tagged(rest);
        if program.is_none() {
            message = body;
        }
    }
    if program.as_deref() == Some("kernel")
        && let Some((uptime, rest)) = message
            .strip_prefix('[')
            .and_then(|text| text.split_once("] "))
        && let Some((seconds, fraction)) = uptime.trim_start().split_once('.')
        && [seconds, fraction]
            .into_iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        message = rest;
    }
    Some(LogLine {
        time_ms,
        program,
        priority,
        message: message.into(),
    })
}

fn rfc5424(text: &str, priority: Option<u8>) -> Option<LogLine> {
    let (stamp, rest) = field(text)?;
    let (_, rest) = field(rest)?; // hostname
    let (app, rest) = field(rest)?;
    let (_, rest) = field(rest)?; // process ID
    let (_, mut rest) = field(rest)?; // message ID
    if let Some(after) = rest.strip_prefix('-') {
        rest = after;
    } else {
        // Structured data uses adjacent bracketed elements. Escaped closing
        // brackets inside parameter values do not end an element.
        while let Some(element) = rest.strip_prefix('[') {
            let mut escaped = false;
            let end = element
                .char_indices()
                .find(|&(_, ch)| {
                    let closes = !escaped && ch == ']';
                    escaped = !escaped && ch == '\\';
                    closes
                })?
                .0;
            rest = &element[end + 1..];
        }
    }
    let message = if rest.is_empty() {
        rest
    } else {
        rest.strip_prefix(' ')?
    };
    Some(LogLine {
        time_ms: iso(stamp)?,
        program: program(app),
        priority,
        message: message.strip_prefix('\u{feff}').unwrap_or(message).into(),
    })
}

pub(super) fn kernel(text: &str) -> Option<LogLine> {
    let (_, rest) = text.split_once(':')?; // kernel facility
    let (name, rest) = rest.split_once(':')?;
    let priority = [
        "emerg", "alert", "crit", "err", "warn", "notice", "info", "debug",
    ]
    .iter()
    .position(|&level| level == name.trim())
    .and_then(|index| u8::try_from(index).ok())?;
    let (stamp, message) = rest.trim_start().split_once(' ')?;
    Some(LogLine {
        time_ms: iso(stamp)?,
        program: Some("kernel".into()),
        priority: Some(priority),
        message: message.into(),
    })
}

fn journal_text(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        return Some(text.into());
    }
    let bytes = value
        .as_array()?
        .iter()
        .map(|byte| u8::try_from(byte.as_u64()?).ok())
        .collect::<Option<Vec<_>>>()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

pub(super) fn journal(text: &str) -> Option<LogLine> {
    let value: Value = serde_json::from_str(text).ok()?;
    let time_us = value
        .get("__REALTIME_TIMESTAMP")?
        .as_str()?
        .parse::<i64>()
        .ok()?;
    let program = if value.get("_TRANSPORT").and_then(Value::as_str) == Some("kernel") {
        Some("kernel".into())
    } else {
        ["SYSLOG_IDENTIFIER", "_COMM"]
            .iter()
            .find_map(|name| program(value.get(name)?.as_str()?))
    };
    let priority = value
        .get("PRIORITY")
        .and_then(Value::as_str)
        .and_then(|priority| priority.parse().ok())
        .filter(|&priority| priority <= 7);
    Some(LogLine {
        time_ms: time_us.div_euclid(1000),
        program,
        priority,
        message: journal_text(value.get("MESSAGE")?)?,
    })
}
