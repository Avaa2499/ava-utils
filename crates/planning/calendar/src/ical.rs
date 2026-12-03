use super::{Error, Event, Response, check_stop};
use au_core::{Ctx, Level};
use cards::{Component, ContentLine, Logical, Problem, components, escape, fold, unescape, unfold};
use jiff::{Timestamp, civil::DateTime, tz::TimeZone};

const EMPTY: &str =
    "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//ava-utils//calendar//EN\r\nEND:VCALENDAR\r\n";

pub(super) fn between(
    source: &str,
    from: i64,
    to: i64,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let lines = lines(source);
    let (calendars, mut skipped) = components(&lines, "VCALENDAR");
    let (entries, problems) = components(&lines, "VEVENT");
    skipped.extend(problems);
    if calendars.is_empty() && skipped.is_empty() && !source.trim().is_empty() {
        skipped.push(Problem {
            line: 1,
            reason: "missing VCALENDAR".into(),
        });
    }
    let mut events = Vec::new();
    for entry in entries {
        check_stop(ctx)?;
        ctx.progress();
        let line = lines[entry.begin].line_no;
        let event = if calendars
            .iter()
            .any(|cal| cal.begin < entry.begin && entry.end < cal.end)
        {
            read_event(&entry)
        } else {
            Err("VEVENT outside VCALENDAR")
        };
        match event {
            Ok(event) if overlaps(&event, from, to) => events.push(event),
            Ok(_) => {}
            Err(reason) => skipped.push(Problem {
                line,
                reason: reason.into(),
            }),
        }
    }
    events.sort_by_key(|event| event.start_ms);
    skipped.sort_by_key(|problem| problem.line);
    for problem in &skipped {
        ctx.log(Level::Yellow, &problem.to_string());
    }
    Ok(Response::Events { events, skipped })
}

fn overlaps(event: &Event, from: i64, to: i64) -> bool {
    event.start_ms < to
        && (event.end_ms > from || (event.start_ms == event.end_ms && event.start_ms == from))
}

fn lines(source: &str) -> Vec<Logical> {
    unfold(source.strip_prefix('\u{feff}').unwrap_or(source))
}

fn date_time(line: &ContentLine) -> Option<(i64, bool)> {
    let raw = &line.value;
    let is_date = raw.len() == 8;
    let utc = raw.ends_with('Z');
    let local = raw.strip_suffix('Z').unwrap_or(raw);
    match line.param("VALUE").map(str::to_ascii_uppercase).as_deref() {
        Some("DATE") if is_date => {}
        Some("DATE-TIME") if !is_date => {}
        None => {}
        _ => return None,
    }
    let digits = |bytes: &[u8]| bytes.iter().all(u8::is_ascii_digit);
    let dt = match local.as_bytes() {
        date if is_date && digits(date) => DateTime::strptime("%Y%m%d", local).ok()?,
        [date @ .., b'T', h1, h2, m1, m2, s1, s2]
            if date.len() == 8 && digits(date) && digits(&[*h1, *h2, *m1, *m2, *s1, *s2]) =>
        {
            DateTime::strptime("%Y%m%dT%H%M%S", local).ok()?
        }
        _ => return None,
    };
    let zone = match line.param("TZID") {
        Some(_) if utc || is_date => return None,
        Some(zone) => TimeZone::get(zone).ok()?,
        None => TimeZone::UTC,
    };
    Some((zone.to_timestamp(dt).ok()?.as_millisecond(), is_date))
}

fn read_event(entry: &Component) -> Result<Event, &'static str> {
    let (start_ms, is_date) = entry
        .get("DTSTART")
        .and_then(date_time)
        .ok_or("invalid DTSTART")?;
    let end_ms = match (entry.get("DTEND"), entry.get("DURATION")) {
        (Some(_), Some(_)) => return Err("both DTEND and DURATION are present"),
        (Some(line), None) => date_time(line)
            .filter(|(_, end_is_date)| *end_is_date == is_date)
            .map(|(ms, _)| ms)
            .filter(|end_ms| *end_ms > start_ms)
            .ok_or("invalid DTEND")?,
        (None, Some(line)) => cards::parse_duration(&line.value)
            .filter(|seconds| *seconds > 0 && (!is_date || seconds % 86_400 == 0))
            .and_then(|seconds| seconds.checked_mul(1000))
            .and_then(|ms| start_ms.checked_add(ms))
            .ok_or("invalid DURATION")?,
        (None, None) if is_date => start_ms + 86_400_000,
        (None, None) => start_ms,
    };
    let text = |name| entry.get(name).map(|line| unescape(&line.value));
    Ok(Event {
        uid: text("UID"),
        title: text("SUMMARY").unwrap_or_default(),
        start_ms,
        end_ms,
        place: text("LOCATION"),
    })
}

pub(super) fn encode(
    title: &str,
    start_ms: i64,
    end_ms: Option<i64>,
    place: Option<&str>,
) -> Result<String, Error> {
    let valid = |value: &str| {
        !value
            .chars()
            .any(|c| c.is_ascii_control() && !matches!(c, '\r' | '\n' | '\t'))
    };
    if title.trim().is_empty() || !valid(title) || place.is_some_and(|place| !valid(place)) {
        return Err(Error::InvalidEvent("empty title or invalid text"));
    }
    if end_ms.is_some_and(|end| end <= start_ms) {
        return Err(Error::InvalidEvent("the end must be after the start"));
    }
    let start = format_time(start_ms)?;
    let end = end_ms.map(format_time).transpose()?;
    let stamp = Timestamp::now().to_zoned_datetime(TimeZone::UTC);
    let mut body = String::from("BEGIN:VEVENT\r\n");
    for line in [
        format!("UID:{}", cards::new_uid()),
        format!("DTSTAMP:{}", stamp.strftime("%Y%m%dT%H%M%SZ")),
        format!("DTSTART:{start}"),
        format!("SUMMARY:{}", escape(title)),
    ] {
        body.push_str(&fold(&line));
    }
    if let Some(end) = end {
        body.push_str(&fold(&format!("DTEND:{end}")));
    }
    if let Some(place) = place {
        body.push_str(&fold(&format!("LOCATION:{}", escape(place))));
    }
    body.push_str("END:VEVENT\r\n");
    Ok(body)
}

fn format_time(ms: i64) -> Result<String, Error> {
    let stamp = Timestamp::from_millisecond(ms)
        .ok()
        .filter(|_| ms % 1000 == 0)
        .map(|stamp| stamp.to_zoned_datetime(TimeZone::UTC))
        .filter(|stamp| stamp.year() >= 0)
        .ok_or(Error::InvalidEvent(
            "time must be a four-digit-year UTC date at whole-second precision",
        ))?;
    Ok(stamp.strftime("%Y%m%dT%H%M%SZ").to_string())
}

pub(super) fn decode(body: &str) -> Result<Event, Error> {
    let lines = unfold(body);
    let (entries, problems) = components(&lines, "VEVENT");
    if let [entry] = entries.as_slice()
        && problems.is_empty()
        && entry.begin == 0
        && entry.end + 1 == lines.len()
    {
        let event = read_event(entry).map_err(|_| Error::InvalidJobRecord)?;
        if event.uid.as_deref().is_some_and(|uid| !uid.is_empty()) {
            return Ok(event);
        }
    }
    Err(Error::InvalidJobRecord)
}

/// Keep the original bytes, including unknown properties and nested components.
pub(super) fn append(
    source: &str,
    body: &str,
    ctx: &mut dyn Ctx<Response>,
) -> Result<String, Error> {
    let source = if source.is_empty() { EMPTY } else { source };
    let lines = lines(source);
    let (calendars, problems) = components(&lines, "VCALENDAR");
    let [calendar] = calendars.as_slice() else {
        return Err(Error::InvalidCalendar);
    };
    if !problems.is_empty()
        || lines[..calendar.begin]
            .iter()
            .chain(&lines[calendar.end + 1..])
            .any(|line| !line.text.trim().is_empty())
    {
        return Err(Error::InvalidCalendar);
    }
    check_stop(ctx)?;
    let bom = if source.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let offset = bom + lines[calendar.end].start;
    let mut result = String::with_capacity(source.len() + body.len());
    result.push_str(&source[..offset]);
    result.push_str(body);
    result.push_str(&source[offset..]);
    Ok(result)
}
