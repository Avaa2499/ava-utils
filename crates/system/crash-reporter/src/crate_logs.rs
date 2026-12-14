//! Read the rotating plain-text logs written by au-core.

use super::*;
use jiff::{civil::DateTime, tz::TimeZone};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::ops::RangeInclusive;
use std::path::Component;

pub(super) fn read(
    root: &Path,
    program: &str,
    range: RangeInclusive<i64>,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) -> Vec<log_reader::LogLine> {
    if !matches!(
        Path::new(program).components().next(),
        Some(Component::Normal(name)) if name == program
    ) || program == "crash-reporter"
    {
        return Vec::new();
    }

    let folder = root.join(program).join("logs");
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            warn(
                ctx,
                warnings,
                format!("Skipped {}: {error}", folder.display()),
            );
            return Vec::new();
        }
    };
    let base = format!("{program}.log");
    let mut pieces = Vec::new();
    for entry in entries {
        if ctx.stopping() {
            return Vec::new();
        }
        ctx.progress();
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warn(
                    ctx,
                    warnings,
                    format!("Skipped an entry in {}: {error}", folder.display()),
                );
                continue;
            }
        };
        let name = entry.file_name();
        if let Some(piece) = name.to_str().and_then(|name| piece(name, &base)) {
            pieces.push((piece, entry.path()));
        }
    }

    // Read the oldest piece first to keep lines in order within the same second.
    pieces.sort_unstable_by(|a, b| b.cmp(a));
    let zone = TimeZone::system();
    let mut lines = Vec::new();
    for (_, path) in pieces {
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        let result = read_piece(&path, program, &range, &zone, ctx, &mut lines);
        match result {
            Ok(0) => {}
            Ok(skipped) => warn(
                ctx,
                warnings,
                format!("Skipped {skipped} unreadable lines in {}", path.display()),
            ),
            Err(error) => warn(
                ctx,
                warnings,
                format!("Skipped {}: {error}", path.display()),
            ),
        }
    }
    lines
}

fn piece(name: &str, base: &str) -> Option<u64> {
    match name.strip_prefix(base)? {
        "" => Some(0),
        suffix => suffix.strip_prefix('.')?.parse().ok(),
    }
}

fn read_piece(
    path: &Path,
    program: &str,
    range: &RangeInclusive<i64>,
    zone: &TimeZone,
    ctx: &mut dyn Ctx<Response>,
    lines: &mut Vec<log_reader::LogLine>,
) -> io::Result<u64> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular log file",
        ));
    }
    let reader = BufReader::new(File::open(path)?);
    let tag = format!("{program}: ");
    let mut skipped = 0;
    for line in reader.lines() {
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        if let Some((time_ms, priority, message)) = parse(&line?, &tag, zone) {
            if range.contains(&time_ms) {
                lines.push(log_reader::LogLine {
                    time_ms,
                    program: Some(program.into()),
                    priority: Some(priority),
                    message: message.into(),
                });
            }
        } else {
            skipped += 1;
        }
    }
    Ok(skipped)
}

fn parse<'a>(line: &'a str, tag: &str, zone: &TimeZone) -> Option<(i64, u8, &'a str)> {
    let (_, rest) = line.split_at_checked(19)?;
    let (fraction, rest) = rest.split_once(' ')?;
    if !matches!(
        fraction.as_bytes(),
        [] | [b'.', b'0'..=b'9', b'0'..=b'9', b'0'..=b'9']
    ) {
        return None;
    }
    let date = &line[..19 + fraction.len()];
    let (level, message) = rest.split_once(' ')?;
    let priority = match level {
        "info" => 6,
        "yellow" => 4,
        "orange" => 3,
        "red" => 2,
        _ => return None,
    };
    let date = date.parse::<DateTime>().ok()?;
    let time = zone
        .to_ambiguous_timestamp(date)
        .earlier()
        .ok()?
        .as_millisecond();
    Some((time, priority, message.strip_prefix(tag)?))
}
