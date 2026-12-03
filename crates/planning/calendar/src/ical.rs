//! Minimal iCalendar (RFC 5545) text handling: just enough to read and edit one kind of
//! component without touching any other byte of the file.
//!
//! Note: todo-list carries a copy of this file. If it grows, move it into a shared library crate.

use std::fmt;

/// One logical line (after unfolding), and where its physical lines sit in the source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logical {
    pub text: String,
    /// Byte range in the source, including the line ending(s).
    pub start: usize,
    pub end: usize,
    /// 1-based physical line number where it starts.
    pub line_no: usize,
}

/// Splits source text into logical lines. Continuation lines start with a space or tab.
pub fn unfold(src: &str) -> Vec<Logical> {
    let mut out: Vec<Logical> = Vec::new();
    let mut pos = 0;
    for (i, phys) in src.split_inclusive('\n').enumerate() {
        let start = pos;
        pos += phys.len();
        let content = phys
            .strip_suffix('\n')
            .map(|s| s.strip_suffix('\r').unwrap_or(s))
            .unwrap_or(phys);
        if let (Some(last), true) = (out.last_mut(), content.starts_with([' ', '\t'])) {
            last.text.push_str(&content[1..]);
            last.end = pos;
            continue;
        }
        out.push(Logical {
            text: content.to_string(),
            start,
            end: pos,
            line_no: i + 1,
        });
    }
    out
}

/// A parsed content line: `NAME;PARAM=VALUE:value`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentLine {
    /// Upper-cased.
    pub name: String,
    /// Names upper-cased, values with surrounding quotes removed.
    pub params: Vec<(String, String)>,
    /// Raw value, still escaped.
    pub value: String,
}

impl ContentLine {
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

pub fn parse_line(text: &str) -> Result<ContentLine, &'static str> {
    let is_name_char = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let name_end = text.find(|c: char| !is_name_char(c)).unwrap_or(text.len());
    if name_end == 0 {
        return Err("line has no property name");
    }
    let name = text[..name_end].to_ascii_uppercase();
    let mut rest = &text[name_end..];
    let mut params = Vec::new();
    loop {
        if let Some(r) = rest.strip_prefix(':') {
            return Ok(ContentLine {
                name,
                params,
                value: r.to_string(),
            });
        }
        let Some(r) = rest.strip_prefix(';') else {
            return Err("expected ':' after property name");
        };
        let pn_end = r.find(|c: char| !is_name_char(c)).unwrap_or(r.len());
        if pn_end == 0 {
            return Err("empty parameter name");
        }
        let pname = r[..pn_end].to_ascii_uppercase();
        let Some(r) = r[pn_end..].strip_prefix('=') else {
            return Err("parameter without '='");
        };
        // Value: a list of plain or quoted parts separated by commas.
        let mut value = String::new();
        let mut r = r;
        loop {
            if let Some(q) = r.strip_prefix('"') {
                let Some(close) = q.find('"') else {
                    return Err("unclosed quote in parameter");
                };
                value.push_str(&q[..close]);
                r = &q[close + 1..];
            } else {
                let end = r.find([';', ':', ',']).unwrap_or(r.len());
                value.push_str(&r[..end]);
                r = &r[end..];
            }
            if let Some(next) = r.strip_prefix(',') {
                value.push(',');
                r = next;
            } else {
                break;
            }
        }
        params.push((pname, value));
        rest = r;
    }
}

/// Undoes TEXT escaping (`\\`, `\;`, `\,`, `\n`).
pub fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// TEXT escaping for property values.
pub fn escape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

/// Folds one logical line to at most 75 bytes per physical line and ends it with CRLF.
pub fn fold(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 8);
    let mut width = 0;
    let mut limit = 75;
    for c in line.chars() {
        if width + c.len_utf8() > limit {
            out.push_str("\r\n ");
            width = 0;
            limit = 74;
        }
        out.push(c);
        width += c.len_utf8();
    }
    out.push_str("\r\n");
    out
}

/// Something in the file that could not be understood. The rest is still used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// 1-based line number in the file.
    pub line: usize,
    pub reason: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.reason)
    }
}

/// One component (e.g. VEVENT) found in the file.
#[derive(Debug, Clone)]
pub struct Component {
    /// Index of the BEGIN line and END line in the logical lines.
    pub begin: usize,
    pub end: usize,
    /// Its own properties (not those of nested components), with their logical line index.
    pub props: Vec<(usize, ContentLine)>,
}

impl Component {
    pub fn get(&self, name: &str) -> Option<&ContentLine> {
        self.props.iter().map(|(_, p)| p).find(|p| p.name == name)
    }
}

/// Finds every `kind` component. Broken ones are reported and skipped; the others are kept.
pub fn components(lines: &[Logical], kind: &str) -> (Vec<Component>, Vec<Problem>) {
    struct Open {
        begin: usize,
        depth: usize,
        props: Vec<(usize, ContentLine)>,
    }
    let mut found = Vec::new();
    let mut problems = Vec::new();
    let mut cur: Option<Open> = None;
    for (i, l) in lines.iter().enumerate() {
        if l.text.trim().is_empty() {
            continue;
        }
        let cl = match parse_line(&l.text) {
            Ok(cl) => cl,
            Err(reason) => {
                if cur.is_some() {
                    problems.push(Problem {
                        line: l.line_no,
                        reason: reason.to_string(),
                    });
                }
                continue;
            }
        };
        let is_kind = cl.value.trim().eq_ignore_ascii_case(kind);
        match cl.name.as_str() {
            "BEGIN" if is_kind => {
                if let Some(open) = cur.take() {
                    problems.push(Problem {
                        line: lines[open.begin].line_no,
                        reason: format!("BEGIN:{kind} without END:{kind}"),
                    });
                }
                cur = Some(Open {
                    begin: i,
                    depth: 0,
                    props: Vec::new(),
                });
            }
            "BEGIN" => {
                if let Some(open) = cur.as_mut() {
                    open.depth += 1;
                }
            }
            "END" => {
                if let Some(mut open) = cur.take() {
                    if open.depth > 0 {
                        open.depth -= 1;
                        cur = Some(open);
                    } else if is_kind {
                        found.push(Component {
                            begin: open.begin,
                            end: i,
                            props: open.props,
                        });
                    } else {
                        problems.push(Problem {
                            line: lines[open.begin].line_no,
                            reason: format!("{kind} closed by END:{}", cl.value.trim()),
                        });
                    }
                }
            }
            _ => {
                if let Some(open) = cur.as_mut()
                    && open.depth == 0
                {
                    open.props.push((i, cl));
                }
            }
        }
    }
    if let Some(open) = cur {
        problems.push(Problem {
            line: lines[open.begin].line_no,
            reason: format!("BEGIN:{kind} without END:{kind}"),
        });
    }
    (found, problems)
}

/// Byte offset of the start of the last `END:VCALENDAR` line, if any.
pub fn calendar_end(lines: &[Logical]) -> Option<usize> {
    lines
        .iter()
        .rev()
        .find(|l| {
            parse_line(l.text.trim()).is_ok_and(|cl| {
                cl.name == "END" && cl.value.trim().eq_ignore_ascii_case("VCALENDAR")
            })
        })
        .map(|l| l.start)
}

/// A new, empty calendar file's text.
pub fn empty_calendar() -> String {
    "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//ava-utils//EN\r\nEND:VCALENDAR\r\n".to_string()
}

// ---------- dates and times ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl Date {
    pub fn new(year: i32, month: u8, day: u8) -> Option<Date> {
        let ok = (0..=9999).contains(&year)
            && (1..=12).contains(&month)
            && day >= 1
            && day <= days_in_month(year, month);
        ok.then_some(Date { year, month, day })
    }

    /// Days since 1970-01-01.
    pub fn days(self) -> i64 {
        days_from_civil(self.year, self.month, self.day)
    }

    pub fn from_days(days: i64) -> Date {
        let (year, month, day) = civil_from_days(days);
        Date { year, month, day }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl Time {
    /// Seconds up to 60 are allowed (leap second).
    pub fn new(hour: u8, minute: u8, second: u8) -> Option<Time> {
        (hour < 24 && minute < 60 && second <= 60).then_some(Time {
            hour,
            minute,
            second,
        })
    }
}

/// How a time is pinned to the world.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Zone {
    /// Local wall-clock time wherever you are.
    Floating,
    Utc,
    /// A named time zone, e.g. "Europe/Paris".
    Tzid(String),
}

/// A date, or a date with a time of day.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Moment {
    pub date: Date,
    /// None means an all-day date.
    pub time: Option<Time>,
    /// Ignored for all-day dates.
    pub zone: Zone,
}

impl Moment {
    pub fn date(date: Date) -> Moment {
        Moment {
            date,
            time: None,
            zone: Zone::Floating,
        }
    }

    pub fn at(date: Date, time: Time, zone: Zone) -> Moment {
        Moment {
            date,
            time: Some(time),
            zone,
        }
    }

    /// Seconds since 1970-01-01 00:00 on the wall clock. Time zones are NOT converted:
    /// all moments are compared as written.
    pub fn wall_seconds(&self) -> i64 {
        let t = self.time.map_or(0, |t| {
            i64::from(t.hour) * 3600 + i64::from(t.minute) * 60 + i64::from(t.second)
        });
        self.date.days() * 86_400 + t
    }

    /// The same kind of moment moved by `secs` seconds (whole days for all-day dates).
    pub fn plus_seconds(&self, secs: i64) -> Moment {
        let total = self.wall_seconds() + secs;
        let date = Date::from_days(total.div_euclid(86_400));
        let time = self.time.map(|_| {
            let s = total.rem_euclid(86_400);
            Time {
                hour: (s / 3600) as u8,
                minute: (s / 60 % 60) as u8,
                second: (s % 60) as u8,
            }
        });
        Moment {
            date,
            time,
            zone: self.zone.clone(),
        }
    }

    /// Reads DTSTART-style properties.
    pub fn from_line(cl: &ContentLine) -> Result<Moment, String> {
        let v = cl.value.trim();
        let bad = || format!("{}: bad date or time {v:?}", cl.name);
        let num = |s: &str| -> Option<u32> {
            if s.bytes().all(|b| b.is_ascii_digit()) {
                s.parse().ok()
            } else {
                None
            }
        };
        let dpart = v.get(..8).ok_or_else(bad)?;
        let date = (|| {
            Date::new(
                num(&dpart[..4])? as i32,
                num(&dpart[4..6])? as u8,
                num(&dpart[6..8])? as u8,
            )
        })()
        .ok_or_else(bad)?;
        if v.len() == 8 {
            return Ok(Moment::date(date));
        }
        let tpart = v.get(8..).ok_or_else(bad)?;
        let tpart = tpart.strip_prefix(['T', 't']).ok_or_else(bad)?;
        let (tpart, utc) = match tpart.strip_suffix(['Z', 'z']) {
            Some(t) => (t, true),
            None => (tpart, false),
        };
        if tpart.len() != 6 {
            return Err(bad());
        }
        let time = (|| {
            Time::new(
                num(&tpart[..2])? as u8,
                num(&tpart[2..4])? as u8,
                num(&tpart[4..6])? as u8,
            )
        })()
        .ok_or_else(bad)?;
        let zone = if utc {
            Zone::Utc
        } else if let Some(tz) = cl.param("TZID") {
            Zone::Tzid(tz.to_string())
        } else {
            Zone::Floating
        };
        Ok(Moment::at(date, time, zone))
    }

    /// Writes it as a property line, e.g. `DTSTART;TZID=Europe/Paris:20260101T100000`.
    pub fn to_line(&self, name: &str) -> String {
        let d = self.date;
        let date = format!("{:04}{:02}{:02}", d.year, d.month, d.day);
        match self.time {
            None => format!("{name};VALUE=DATE:{date}"),
            Some(t) => {
                let time = format!("{date}T{:02}{:02}{:02}", t.hour, t.minute, t.second);
                match &self.zone {
                    Zone::Floating => format!("{name}:{time}"),
                    Zone::Utc => format!("{name}:{time}Z"),
                    Zone::Tzid(tz) => format!("{name};TZID=\"{tz}\":{time}"),
                }
            }
        }
    }

    /// Checks that it can be written without breaking the file.
    pub fn check(&self) -> Result<(), String> {
        if let (Some(_), Zone::Tzid(tz)) = (self.time, &self.zone)
            && (tz.is_empty() || tz.contains('"') || tz.chars().any(char::is_control))
        {
            return Err(format!("bad time zone name {tz:?}"));
        }
        Ok(())
    }

    /// The current moment in UTC.
    pub fn now_utc() -> Moment {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let midnight = Time {
            hour: 0,
            minute: 0,
            second: 0,
        };
        Moment::at(Date::from_days(0), midnight, Zone::Utc).plus_seconds(secs)
    }
}

/// Parses an iCalendar DURATION like `PT1H30M`, `P1D`, `-P2W`. Returns seconds.
pub fn parse_duration(v: &str) -> Option<i64> {
    let v = v.trim();
    let (sign, v) = match v.as_bytes().first()? {
        b'-' => (-1, &v[1..]),
        b'+' => (1, &v[1..]),
        _ => (1, v),
    };
    let mut rest = v.strip_prefix(['P', 'p'])?;
    let mut total: i64 = 0;
    let mut in_time = false;
    let mut any = false;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix(['T', 't']) {
            in_time = true;
            rest = r;
            continue;
        }
        let n_end = rest.find(|c: char| !c.is_ascii_digit())?;
        let n: i64 = rest[..n_end].parse().ok()?;
        let unit = rest[n_end..].chars().next()?.to_ascii_uppercase();
        let mult = match (unit, in_time) {
            ('W', false) => 7 * 86_400,
            ('D', false) => 86_400,
            ('H', true) => 3600,
            ('M', true) => 60,
            ('S', true) => 1,
            _ => return None,
        };
        total = total.checked_add(n.checked_mul(mult)?)?;
        any = true;
        rest = &rest[n_end + 1..];
    }
    any.then_some(sign * total)
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 0,
    }
}

// Howard Hinnant's civil calendar algorithms.
fn days_from_civil(y: i32, m: u8, d: u8) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i32, u8, u8) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u8;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y as i32, m, d)
}

/// A fresh unique id for a new component.
pub fn new_uid() -> String {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    // RandomState is seeded randomly, which keeps ids apart across runs and machines.
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(nanos);
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    format!("{nanos:x}-{:016x}@ava-utils", h.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfold_joins_continuations_and_keeps_offsets() {
        let src = "A:1\r\nB:long\r\n  part\r\nC:3";
        let l = unfold(src);
        assert_eq!(l.len(), 3);
        assert_eq!(l[1].text, "B:long part");
        assert_eq!(&src[l[1].start..l[1].end], "B:long\r\n  part\r\n");
        assert_eq!(l[2].line_no, 4);
    }

    #[test]
    fn parse_line_with_quoted_params() {
        let cl = parse_line("dtstart;tzid=\"A:B;C\";x=1,2:2026").unwrap();
        assert_eq!(cl.name, "DTSTART");
        assert_eq!(cl.param("TZID"), Some("A:B;C"));
        assert_eq!(cl.param("X"), Some("1,2"));
        assert_eq!(cl.value, "2026");
        assert!(parse_line("no colon").is_err());
        assert!(parse_line(":x").is_err());
    }

    #[test]
    fn escape_round_trip() {
        let s = "a, b; c\\d\nnext";
        assert_eq!(unescape(&escape(s)), s);
    }

    #[test]
    fn fold_keeps_lines_short_and_unfolds_back() {
        let long = format!("SUMMARY:{}", "é".repeat(100));
        let folded = fold(&long);
        assert!(folded.split("\r\n").all(|l| l.len() <= 75));
        assert_eq!(unfold(&folded)[0].text, long);
    }

    #[test]
    fn components_skip_broken_and_nested() {
        let src = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:a\nBEGIN:VALARM\nSUMMARY:x\nEND:VALARM\nEND:VEVENT\nBEGIN:VEVENT\nSUMMARY:broken\nBEGIN:VEVENT\nSUMMARY:b\nEND:VEVENT\nEND:VCALENDAR\n";
        let lines = unfold(src);
        let (c, p) = components(&lines, "VEVENT");
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].props.len(), 1);
        assert_eq!(c[0].get("SUMMARY").unwrap().value, "a");
        assert_eq!(c[1].get("SUMMARY").unwrap().value, "b");
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].line, 8);
    }

    #[test]
    fn moments_parse_and_write() {
        for (line, back) in [
            ("DTSTART;VALUE=DATE:20260229", None),
            ("DTSTART:20261203T101500Z", None),
            ("DTSTART:20261203T101500", None),
            (
                "DTSTART;TZID=Europe/Paris:20261203T101500",
                Some("DTSTART;TZID=\"Europe/Paris\":20261203T101500"),
            ),
        ] {
            let cl = parse_line(line).unwrap();
            if line.contains("20260229") {
                assert!(Moment::from_line(&cl).is_err(), "2026 is not a leap year");
                continue;
            }
            let m = Moment::from_line(&cl).unwrap();
            assert_eq!(m.to_line("DTSTART"), back.unwrap_or(line));
        }
        for bad in [
            "DTSTART:2026",
            "DTSTART:20261301",
            "DTSTART:20261203T256000",
        ] {
            assert!(
                Moment::from_line(&parse_line(bad).unwrap()).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn date_arithmetic() {
        let d = Date::new(2024, 2, 28).unwrap();
        assert_eq!(
            Date::from_days(d.days() + 1),
            Date::new(2024, 2, 29).unwrap()
        );
        assert_eq!(Date::new(1970, 1, 1).unwrap().days(), 0);
        let m = Moment::at(d, Time::new(23, 30, 0).unwrap(), Zone::Utc).plus_seconds(3600);
        assert_eq!(m.date, Date::new(2024, 2, 29).unwrap());
        assert_eq!(m.time, Time::new(0, 30, 0));
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("PT1H30M"), Some(5400));
        assert_eq!(parse_duration("P1W"), Some(604_800));
        assert_eq!(parse_duration("-P1DT1S"), Some(-86_401));
        assert_eq!(parse_duration("P"), None);
        assert_eq!(parse_duration("P1H"), None);
    }

    #[test]
    fn uids_differ() {
        assert_ne!(new_uid(), new_uid());
    }
}
