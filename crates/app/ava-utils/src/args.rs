//! Small strict parsers shared by the adapters.

/// A time as Unix milliseconds (`1796288400000`) or RFC 3339 (`2026-12-03T09:00:00Z`).
pub fn time_ms(text: &str) -> Result<i64, String> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        return text
            .parse()
            .map_err(|_| format!("{text:?} is not a valid time in milliseconds"));
    }
    text.parse::<jiff::Timestamp>()
        .map(|t| t.as_millisecond())
        .map_err(|_| {
            format!("{text:?} is not a time: use Unix milliseconds or RFC 3339 like 2026-12-03T09:00:00Z")
        })
}

/// The value after a flag.
pub fn value<'a>(
    flag: &str,
    options: &mut impl Iterator<Item = &'a String>,
) -> Result<&'a String, String> {
    options
        .next()
        .ok_or_else(|| format!("{flag} needs a value"))
}
