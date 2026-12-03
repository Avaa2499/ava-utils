use crate::{Ctx, LogLine, Response, parse};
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

pub(super) fn files(folder: &Path, data: &Path, ctx: &mut dyn Ctx<Response>, reply: &mut Response) {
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
        if ctx.stopping() {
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
            if ctx.stopping() {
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
                    read_file(&path, ctx, reply, &mut lines);
                    reply.lines.extend(lines);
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
) {
    let open = || -> io::Result<_> {
        let file = File::open(path)?;
        let time = Timestamp::try_from(file.metadata()?.modified()?).map_err(io::Error::other)?;
        let time = time.to_zoned_datetime(TimeZone::system());
        let source: Box<dyn Read> = if path.extension().is_some_and(|ext| ext == "gz") {
            Box::new(MultiGzDecoder::new(file))
        } else {
            Box::new(file)
        };
        Ok((source, time))
    };
    match open() {
        Ok((source, time)) => read_lines(source, path, ctx, reply, lines, |text| {
            parse::file(text, &time)
        }),
        Err(error) => reply.skip(ctx, path, error),
    }
}

fn read_lines(
    source: impl Read,
    path: &Path,
    ctx: &mut dyn Ctx<Response>,
    reply: &mut Response,
    lines: &mut Vec<LogLine>,
    parse: impl Fn(&str) -> Option<LogLine>,
) {
    let mut reader = BufReader::new(source);
    let mut bytes = Vec::new();
    let mut unreadable = 0u64;
    while !ctx.stopping() {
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
                reply.skip(ctx, path, error);
                break;
            }
        };
        let eof = chunk.is_empty();
        if eof && bytes.is_empty() {
            break;
        }
        let end = chunk.iter().position(|&byte| byte == b'\n');
        let count = end.map_or(chunk.len(), |end| end + 1);
        bytes.extend_from_slice(&chunk[..count]);
        reader.consume(count);
        ctx.progress();
        if end.is_some() || eof {
            let text = String::from_utf8_lossy(&bytes);
            let text = text.trim_end_matches(['\r', '\n']);
            if !text.is_empty() {
                match parse(text) {
                    Some(line) => lines.push(line),
                    None => unreadable += 1,
                }
            }
            bytes.clear();
        }
    }
    if unreadable > 0 {
        reply.skip(
            ctx,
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
) {
    read_command(
        path,
        &[
            "--kernel",
            "--decode",
            "--time-format",
            "iso",
            "--nopager",
            "--color=never",
            "--force-prefix",
        ],
        false,
        ctx,
        reply,
        lines,
        parse::kernel,
    );
}

pub(super) fn journal(
    path: &Path,
    ctx: &mut dyn Ctx<Response>,
    reply: &mut Response,
    lines: &mut Vec<LogLine>,
) {
    read_command(
        path,
        &["--quiet", "--no-pager", "--output=json", "--all"],
        true,
        ctx,
        reply,
        lines,
        parse::journal,
    );
}

fn read_command(
    path: &Path,
    arguments: &[&str],
    optional: bool,
    ctx: &mut dyn Ctx<Response>,
    reply: &mut Response,
    lines: &mut Vec<LogLine>,
    parse: fn(&str) -> Option<LogLine>,
) {
    if ctx.stopping() {
        return;
    }
    // A timed read lets the job stop even if the command has no output ready.
    let setup = UnixStream::pair().and_then(|(read, write)| {
        read.set_read_timeout(Some(STOP_INTERVAL))?;
        Ok((read, write))
    });
    let (read, write) = match setup {
        Ok(pair) => pair,
        Err(error) => return reply.skip(ctx, path, error),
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
        Err(error) => return reply.skip(ctx, path, error),
    };
    ctx.progress();
    read_lines(read, path, ctx, reply, lines, parse);
    loop {
        if ctx.stopping() {
            let _ = child.kill();
            if let Err(error) = child.wait() {
                reply.skip(ctx, path, error);
            }
            return;
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return,
            Ok(Some(status)) => return reply.skip(ctx, path, status),
            Ok(None) => thread::sleep(STOP_INTERVAL),
            Err(error) => return reply.skip(ctx, path, error),
        }
    }
}
