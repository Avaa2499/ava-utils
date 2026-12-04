use super::*;

const BEFORE_MS: i64 = 30_000;
const MATCH_MS: i64 = 5_000;

pub(super) fn collect(
    crash: Crash,
    coredump_dir: &Path,
    crate_logs_dir: Option<&Path>,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) -> Result<Report, Error> {
    let time = i64::try_from(crash.time_ms).map_err(|_| Error::InvalidSignal)?;
    let log_reader::Response { lines, issues } = log_reader::run(
        log_reader::Request::Read {
            from_ms: Some(time.saturating_sub(BEFORE_MS)),
            to_ms: Some(time.saturating_add(MATCH_MS)),
            program: None,
            priority: None,
        },
        &mut LogCtx(ctx),
    )
    .map_err(|e| io::Error::other(e.to_string()))?;
    warnings.extend(
        issues
            .into_iter()
            .map(|issue| format!("Skipped {:?}: {}", issue.path, issue.reason)),
    );

    let mut kernel = None;
    let mut core_dumped = matches!(crash.source.as_str(), "coredump" | "systemd-coredump");
    let mut logs = Vec::new();
    for line in lines {
        if ctx.stopping() {
            return Err(Error::Stopped);
        }
        ctx.progress();
        let source = line.program.as_deref();
        let distance = line.time_ms.abs_diff(time);
        if distance <= MATCH_MS as u64
            && let Some(pid) = crash.pid
        {
            if source == Some("kernel")
                && kernel_matches(&line.message, &crash.program, pid)
                && kernel.as_ref().is_none_or(|(best, _)| distance < *best)
            {
                kernel = Some((distance, line.message.clone()));
            }
            if matches!(source, Some("systemd-coredump" | "(sd-coredump)"))
                && line
                    .message
                    .starts_with(&format!("Process {pid} ({}) ", crash.program))
                && line.message.contains(" dumped core.")
            {
                core_dumped = true;
            }
        }
        if line.time_ms <= time && source == Some(&crash.program) {
            logs.push(line);
        }
    }
    if matches!(crash.source.as_str(), "crate" | "runtime")
        && let Some(root) = crate_logs_dir
    {
        let own_logs = crate_logs::read(
            root,
            &crash.program,
            time.saturating_sub(BEFORE_MS)..=time,
            ctx,
            warnings,
        );
        logs.extend(own_logs);
        logs.sort_by_key(|line| line.time_ms);
    }
    if let Some(pid) = crash.pid {
        core_dumped |= saved_dump(
            coredump_dir,
            &crash.program,
            pid,
            crash.time_ms,
            ctx,
            warnings,
        );
    }
    if ctx.stopping() {
        return Err(Error::Stopped);
    }

    let kernel_message = kernel
        .map(|(_, message)| message)
        .or_else(|| (crash.source == "kernel").then(|| crash.detail.clone()));
    Ok(Report {
        program: crash.program,
        kind: crash.kind,
        pid: crash.pid,
        first_time_ms: crash.time_ms,
        time_ms: crash.time_ms,
        occurrences: 1,
        detail: crash.detail,
        kernel_message,
        core_dumped,
        logs,
    })
}

fn kernel_matches(message: &str, program: &str, pid: u64) -> bool {
    let tag = format!("{program}[{pid}]");
    message.starts_with(&format!("{tag}: segfault"))
        || message.starts_with(&format!("traps: {tag} "))
        || message.contains(&format!("Killed process {pid} ({program})"))
}

fn saved_dump(
    dir: &Path,
    program: &str,
    pid: u64,
    time_ms: u64,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) -> bool {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return false,
        Err(error) => {
            warn(ctx, warnings, format!("Skipped {}: {error}", dir.display()));
            return false;
        }
    };
    let native_prefix = format!("core.{program}.");
    let systemd_prefix = format!("core.{}.", program.replace('.', "\\x2e"));
    for entry in entries {
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        let result = entry.and_then(|entry| Ok((entry.file_type()?, entry.file_name())));
        match result {
            Ok((kind, name)) if kind.is_file() => {
                let name = name.to_string_lossy();
                let stem = [".zst", ".lz4", ".xz"]
                    .iter()
                    .find_map(|ext| name.strip_suffix(ext))
                    .unwrap_or(&name);
                let native = stem
                    .strip_prefix(&native_prefix)
                    .and_then(|fields| fields.split_once('.'))
                    .and_then(|(pid, seconds)| {
                        Some((
                            pid.parse::<u64>().ok()?,
                            seconds.parse::<u64>().ok()?.checked_mul(1000)?,
                        ))
                    });
                let systemd = stem.strip_prefix(&systemd_prefix).and_then(|fields| {
                    let mut fields = fields.rsplitn(4, '.');
                    let micros = fields.next()?.parse::<u64>().ok()?;
                    let pid = fields.next()?.parse::<u64>().ok()?;
                    (fields.count() == 2).then_some((pid, micros / 1000))
                });
                if native.or(systemd).is_some_and(|(found_pid, stamp)| {
                    found_pid == pid && stamp.abs_diff(time_ms) <= MATCH_MS as u64
                }) {
                    return true;
                }
            }
            Ok(_) => {}
            Err(error) => warn(
                ctx,
                warnings,
                format!("Skipped an entry in {}: {error}", dir.display()),
            ),
        }
    }
    false
}

struct LogCtx<'a>(&'a mut dyn Ctx<Response>);

impl Ctx<log_reader::Response> for LogCtx<'_> {
    fn progress(&mut self) {
        self.0.progress();
    }
    fn setting(&self, name: &str) -> Option<String> {
        self.0.setting(name)
    }
    fn log(&mut self, level: Level, message: &str) {
        self.0.log(level, message);
    }
    fn data_dir(&self) -> &Path {
        self.0.data_dir()
    }
    fn emit(&mut self, _: log_reader::Response) {}
    fn job_id(&self) -> &str {
        self.0.job_id()
    }
    fn stopping(&self) -> bool {
        self.0.stopping()
    }
}
