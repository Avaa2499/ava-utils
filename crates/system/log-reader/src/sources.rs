use crate::{Budget, Ctx, Filter, LogLine, MAX_LINE_BYTES, MAX_LINES, ReadIssue, Response, parse};
use flate2::read::MultiGzDecoder;
use jiff::{Timestamp, tz::TimeZone};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

const STOP_INTERVAL: Duration = Duration::from_millis(100);

pub(super) fn files(
    folder: &Path,
    data: &Path,
    ctx: &mut dyn Ctx<Response>,
    reply: &mut Response,
    filter: &Filter,
    budget: &mut Budget,
) {
    if ctx.stopping() {
        return;
    }
    let folder = match folder.canonicalize() {
        Ok(path) => path,
        Err(error) => return reply.skip(ctx, folder, error),
    };
    let data = data.canonicalize().unwrap_or_else(|_| data.to_path_buf());
    let mut folders = vec![folder];
    while let Some(folder) = folders.pop() {
        if ctx.stopping() || budget.cut() {
            break;
        }
        if folder.starts_with(&data) {
            continue;
        }
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) => {
                reply.skip(ctx, &folder, error);
                continue;
            }
        };
        for entry in entries {
            if ctx.stopping() || budget.cut() {
                return;
            }
            ctx.progress();
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    reply.skip(ctx, &folder, error);
                    continue;
                }
            };
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    // Journald's binary store is read by journalctl.
                    if entry.file_name() != "journal" {
                        folders.push(path);
                    }
                }
                Ok(kind) if is_log(&path) => {
                    if !kind.is_file() {
                        reply.skip(ctx, &path, "expected a regular log file");
                        continue;
                    }
                    let mut lines = Vec::new();
                    read_file(&path, ctx, reply, &mut lines, filter, budget);
                    reply.lines.extend(lines);
                    if budget.cut() {
                        return;
                    }
                }
                Ok(_) => {}
                Err(error) => reply.skip(ctx, &path, error),
            }
        }
    }
}

fn is_log(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let name = name.strip_suffix(".gz").unwrap_or(name);
    let (base, suffix) = name.split_once(".log").map_or_else(
        || {
            let offset = name.find(['.', '-']).unwrap_or(name.len());
            (&name[..offset], &name[offset..])
        },
        |(base, suffix)| (&name[..base.len() + 4], suffix),
    );
    (base.ends_with(".log")
        || matches!(
            base,
            "syslog"
                | "messages"
                | "debug"
                | "secure"
                | "maillog"
                | "auth"
                | "kern"
                | "cron"
                | "daemon"
        ))
        && (suffix.is_empty()
            || suffix.strip_prefix(['.', '-']).is_some_and(|number| {
                !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
            }))
}

fn read_file(
    path: &Path,
    ctx: &mut dyn Ctx<Response>,
    reply: &mut Response,
    lines: &mut Vec<LogLine>,
    filter: &Filter,
    budget: &mut Budget,
) {
    let open = || -> io::Result<_> {
        let file = File::open(path)?;
        let modified = file.metadata()?.modified()?;
        if let Some(from) = filter.from_ms
            && modified
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .and_then(|age| i64::try_from(age.as_millis()).ok())
                .is_some_and(|mtime| mtime < from)
        {
            return Ok(None);
        }
        let time = Timestamp::try_from(modified).map_err(io::Error::other)?;
        let time = time.to_zoned_datetime(TimeZone::system());
        let source: Box<dyn Read> = if path.extension().is_some_and(|ext| ext == "gz") {
            Box::new(MultiGzDecoder::new(file))
        } else {
            Box::new(file)
        };
        Ok(Some((source, time)))
    };
    match open() {
        Ok(Some((source, time))) => {
            let mut output = Output {
                ctx,
                reply,
                lines,
                filter,
                budget,
            };
            read_lines(source, path, &mut output, |text| parse::file(text, &time));
        }
        Ok(None) => {}
        Err(error) => reply.skip(ctx, path, error),
    }
}

struct Output<'a> {
    ctx: &'a mut dyn Ctx<Response>,
    reply: &'a mut Response,
    lines: &'a mut Vec<LogLine>,
    filter: &'a Filter,
    budget: &'a mut Budget,
}

fn read_lines(
    source: impl Read,
    path: &Path,
    output: &mut Output<'_>,
    parse: impl Fn(&str) -> Option<LogLine>,
) {
    let mut reader = BufReader::new(source);
    let mut bytes = Vec::new();
    let mut too_long = false;
    let mut unreadable = 0u64;
    while !output.ctx.stopping() && !output.budget.cut() {
        let chunk = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                continue;
            }
            Err(error) => {
                output.reply.skip(output.ctx, path, error);
                break;
            }
        };
        let eof = chunk.is_empty();
        if eof && bytes.is_empty() && !too_long {
            break;
        }
        let end = chunk.iter().position(|&byte| byte == b'\n');
        let count = end.map_or(chunk.len(), |end| end + 1);
        let content = end.unwrap_or(chunk.len());
        if !too_long {
            let room = MAX_LINE_BYTES.saturating_sub(bytes.len());
            if content > room {
                bytes.extend_from_slice(&chunk[..room]);
                too_long = true;
            } else {
                bytes.extend_from_slice(&chunk[..content]);
            }
        }
        reader.consume(count);
        output.ctx.progress();
        if end.is_some() || eof {
            if too_long {
                unreadable += 1;
            } else {
                let text = String::from_utf8_lossy(&bytes);
                let text = text.trim_end_matches('\r');
                if !text.is_empty() {
                    match parse(text) {
                        Some(line) if output.filter.keeps(&line) => {
                            if !output.budget.keep(line, output.lines) {
                                output.reply.issues.push(ReadIssue {
                                    path: path.into(),
                                    reason: format!("result cut at {MAX_LINES} lines"),
                                });
                                break;
                            }
                        }
                        Some(_) => {}
                        None => unreadable += 1,
                    }
                }
            }
            bytes.clear();
            too_long = false;
        }
    }
    if unreadable > 0 {
        output.reply.skip(
            output.ctx,
            path,
            format_args!("{unreadable} unrecognized log lines"),
        );
    }
}

pub(super) fn kernel(
    path: &Path,
    ctx: &mut dyn Ctx<Response>,
    reply: &mut Response,
    lines: &mut Vec<LogLine>,
    filter: &Filter,
    budget: &mut Budget,
) {
    let mut arguments: Vec<String> = [
        "--kernel",
        "--decode",
        "--time-format",
        "iso",
        "--nopager",
        "--color=never",
        "--force-prefix",
    ]
    .map(String::from)
    .to_vec();
    arguments.extend(time_arguments(filter));
    let mut output = Output {
        ctx,
        reply,
        lines,
        filter,
        budget,
    };
    read_command(path, &arguments, false, &mut output, parse::kernel);
}

pub(super) fn journal(
    path: &Path,
    ctx: &mut dyn Ctx<Response>,
    reply: &mut Response,
    lines: &mut Vec<LogLine>,
    filter: &Filter,
    budget: &mut Budget,
) {
    let mut arguments: Vec<String> = ["--quiet", "--no-pager", "--output=json", "--all"]
        .map(String::from)
        .to_vec();
    arguments.extend(time_arguments(filter));
    let mut output = Output {
        ctx,
        reply,
        lines,
        filter,
        budget,
    };
    read_command(path, &arguments, true, &mut output, parse::journal);
}

fn time_arguments(filter: &Filter) -> Vec<String> {
    let mut arguments = Vec::new();
    if let Some(from) = filter.from_ms {
        arguments.push(format!("--since=@{}", from.div_euclid(1000)));
    }
    if let Some(to) = filter.to_ms {
        let seconds = to.div_euclid(1000) + i64::from(to.rem_euclid(1000) != 0);
        arguments.push(format!("--until=@{seconds}"));
    }
    arguments
}

fn read_command(
    path: &Path,
    arguments: &[String],
    optional: bool,
    output: &mut Output<'_>,
    parse: fn(&str) -> Option<LogLine>,
) {
    if output.ctx.stopping() {
        return;
    }
    // A timed read lets the job stop even if the command has no output ready.
    let setup = UnixStream::pair().and_then(|(read, write)| {
        read.set_read_timeout(Some(STOP_INTERVAL))?;
        Ok((read, write))
    });
    let (read, write) = match setup {
        Ok(pair) => pair,
        Err(error) => return output.reply.skip(output.ctx, path, error),
    };
    let mut child = match Command::new(path)
        .args(arguments)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::from(OwnedFd::from(write)))
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) if optional && error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => return output.reply.skip(output.ctx, path, error),
    };
    output.ctx.progress();
    read_lines(read, path, output, parse);
    if output.budget.cut() {
        let _ = child.kill();
        let _ = child.wait();
        return;
    }
    loop {
        if output.ctx.stopping() {
            let _ = child.kill();
            if let Err(error) = child.wait() {
                output.reply.skip(output.ctx, path, error);
            }
            return;
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return,
            Ok(Some(status)) => return output.reply.skip(output.ctx, path, status),
            Ok(None) => thread::sleep(STOP_INTERVAL),
            Err(error) => return output.reply.skip(output.ctx, path, error),
        }
    }
}
