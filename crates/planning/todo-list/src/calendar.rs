use super::*;
use cards::{Component, ContentLine, Logical};
use jiff::{Timestamp, civil::DateTime, tz::TimeZone};
use std::collections::HashSet;

const EMPTY: &str =
    "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//ava-utils//todo-list//EN\r\nEND:VCALENDAR\r\n";
const DUE_FRACTION: &str = "X-AVA-DUE-MILLISECOND";

pub(super) struct Calendar {
    pub source: String,
    pub unreadable: Vec<String>,
    pub identity: jobs::Identity,
    lines: Vec<Logical>,
    tasks: Vec<(Component, Task)>,
    end: usize,
}

impl Calendar {
    pub fn load(path: &Path, ctx: &mut dyn Ctx<Response>) -> Result<Self, Error> {
        let identity = match fs::symlink_metadata(path) {
            Ok(metadata) if !metadata.is_file() => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "expected a regular calendar file",
                )
                .into());
            }
            Ok(metadata) => jobs::Identity::from(&metadata),
            Err(error) if error.kind() == io::ErrorKind::NotFound => jobs::Identity::Missing,
            Err(error) => return Err(error.into()),
        };
        let mut source = match read_optional(path)? {
            Some(bytes) => String::from_utf8(bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
            None => EMPTY.into(),
        };
        if source.starts_with('\u{feff}') {
            source.drain(..'\u{feff}'.len_utf8());
        }
        if source.trim().is_empty() {
            source = EMPTY.into();
        }
        ctx.progress();
        check_stop(ctx)?;
        let lines = cards::unfold(&source);
        let mut content = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| !line.text.trim().is_empty());
        let (Some((begin, first)), Some((end_index, last))) = (content.next(), content.next_back())
        else {
            return Err(Error::InvalidCalendar);
        };
        if !first.text.eq_ignore_ascii_case("BEGIN:VCALENDAR")
            || !last.text.eq_ignore_ascii_case("END:VCALENDAR")
            || content.any(|(_, line)| {
                line.text.eq_ignore_ascii_case("BEGIN:VCALENDAR")
                    || line.text.eq_ignore_ascii_case("END:VCALENDAR")
            })
        {
            return Err(Error::InvalidCalendar);
        }
        let end = last.start;
        let (components, problems) = cards::components(&lines, "VTODO");
        let mut unreadable = Vec::new();
        let mut warn = |ctx: &mut dyn Ctx<Response>, message: String| {
            ctx.log(Level::Yellow, &message);
            unreadable.push(message);
        };
        for problem in &problems {
            warn(ctx, problem.to_string());
        }

        let mut tasks = Vec::new();
        let mut seen = HashSet::new();
        for component in components {
            let line = lines[component.begin].line_no;
            let last = lines[component.end].line_no;
            let parsed = if component.begin <= begin || component.end >= end_index {
                Err("VTODO outside VCALENDAR")
            } else if problems
                .iter()
                .any(|problem| (line..=last).contains(&problem.line))
            {
                Err("broken VTODO")
            } else {
                parse_task(&component)
            };
            match parsed {
                Ok(task) if seen.insert(task.uid.clone()) => tasks.push((component, task)),
                Ok(_) => warn(ctx, format!("line {line}: duplicate task UID")),
                Err(reason) => warn(ctx, format!("line {line}: {reason}")),
            }
            ctx.progress();
            check_stop(ctx)?;
        }
        Ok(Self {
            source,
            unreadable,
            identity,
            lines,
            tasks,
            end,
        })
    }

    pub fn list(self, by: Option<i64>) -> Response {
        let mut tasks: Vec<_> = self
            .tasks
            .into_iter()
            .map(|(_, task)| task)
            .filter(|task| {
                by.is_none_or(|by| !task.done && task.due_ms.is_some_and(|due| due <= by))
            })
            .collect();
        tasks.sort_by(|a, b| {
            (a.due_ms.is_none(), a.due_ms, &a.uid).cmp(&(b.due_ms.is_none(), b.due_ms, &b.uid))
        });
        Response::Tasks {
            tasks,
            unreadable: self.unreadable,
        }
    }

    pub fn add(&mut self, title: String, due_ms: Option<i64>) -> Result<Task, Error> {
        let task = Task {
            uid: cards::new_uid(),
            title,
            due_ms,
            done: false,
        };
        let stamp = Timestamp::now().to_zoned_datetime(TimeZone::UTC);
        let stamp = stamp.strftime("%Y%m%dT%H%M%SZ");
        let mut component = format!("BEGIN:VTODO\r\nUID:{}\r\nDTSTAMP:{stamp}\r\n", task.uid);
        component.push_str(&summary(&task.title));
        component.push_str(&due_lines(due_ms)?);
        component.push_str(status(false));
        component.push_str("END:VTODO\r\n");
        self.source.insert_str(self.end, &component);
        Ok(task)
    }

    pub fn change(
        &mut self,
        uid: &str,
        title: Option<String>,
        due: DueChange,
        done: Option<bool>,
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<Task, Error> {
        let Some(index) = self.tasks.iter().position(|(_, task)| task.uid == uid) else {
            return Err(Error::NotFound(uid.into()));
        };
        let (component, mut task) = self.tasks.swap_remove(index);
        let mut insert = String::new();
        let replace_title = title.is_some();
        if let Some(title) = title {
            insert.push_str(&summary(&title));
            task.title = title;
        }
        let replace_due = !matches!(due, DueChange::Keep);
        if replace_due {
            task.due_ms = match due {
                DueChange::Set(ms) => Some(ms),
                DueChange::Clear | DueChange::Keep => None,
            };
            insert.push_str(&due_lines(task.due_ms)?);
        }
        if let Some(done) = done {
            insert.push_str(status(done));
            task.done = done;
        }

        self.source
            .insert_str(self.lines[component.end].start, &insert);
        for (index, property) in component.props.iter().rev() {
            let remove = match property.name.as_str() {
                "SUMMARY" => replace_title,
                "DUE" | DUE_FRACTION | "DURATION" => replace_due,
                "STATUS" | "COMPLETED" | "PERCENT-COMPLETE" => done.is_some(),
                _ => false,
            };
            if remove {
                let line = &self.lines[*index];
                self.source.replace_range(line.start..line.end, "");
            }
            ctx.progress();
            check_stop(ctx)?;
        }
        Ok(task)
    }
}

fn summary(title: &str) -> String {
    cards::fold(&format!("SUMMARY:{}", cards::escape(title)))
}

fn status(done: bool) -> &'static str {
    if done {
        "STATUS:COMPLETED\r\n"
    } else {
        "STATUS:NEEDS-ACTION\r\n"
    }
}

fn due_lines(due_ms: Option<i64>) -> Result<String, Error> {
    let Some(ms) = due_ms else {
        return Ok(String::new());
    };
    let time = Timestamp::from_millisecond(ms)
        .ok()
        .map(|stamp| stamp.to_zoned_datetime(TimeZone::UTC))
        .filter(|time| (1..=9999).contains(&time.year()))
        .ok_or(Error::InvalidDue(ms))?;
    let mut lines = format!("DUE:{}\r\n", time.strftime("%Y%m%dT%H%M%SZ"));
    let fraction = ms.rem_euclid(1000);
    if fraction != 0 {
        lines.push_str(&format!("{DUE_FRACTION}:{fraction}\r\n"));
    }
    Ok(lines)
}

fn parse_task(component: &Component) -> Result<Task, &'static str> {
    let uid = component
        .get("UID")
        .map(|line| cards::unescape(&line.value))
        .filter(|uid| !uid.trim().is_empty())
        .ok_or("task has no UID")?;
    let title = component
        .get("SUMMARY")
        .map(|line| cards::unescape(&line.value))
        .unwrap_or_default();
    let done = component
        .get("STATUS")
        .is_some_and(|line| line.value.eq_ignore_ascii_case("COMPLETED"))
        || component.get("COMPLETED").is_some();
    let due_ms = component
        .get("DUE")
        .map(|line| parse_due(line).ok_or("invalid DUE"))
        .transpose()?;
    let due_ms = match (due_ms, component.get(DUE_FRACTION)) {
        (Some(ms), Some(line)) => {
            let fraction = line
                .value
                .parse::<i64>()
                .ok()
                .filter(|ms| (0..1000).contains(ms))
                .ok_or("invalid due millisecond")?;
            Some(ms + fraction)
        }
        _ => due_ms,
    };
    Ok(Task {
        uid,
        title,
        due_ms,
        done,
    })
}

fn parse_due(line: &ContentLine) -> Option<i64> {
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
    Some(zone.to_timestamp(dt).ok()?.as_millisecond())
}
