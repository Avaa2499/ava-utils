use super::*;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        match self.0.try_wait() {
            Ok(Some(_)) => {}
            _ => {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }
}

pub(super) fn run(
    name: &'static str,
    command: &mut Command,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Vec<u8>, Error> {
    check_stop(ctx)?;
    let failure = |message| Error::Tool { name, message };
    let progress = AtomicU64::new(0);
    thread::scope(|scope| {
        // Drop the child before the scope joins its pipe readers on an error.
        let mut child = Process(
            command
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|error| failure(error.to_string()))?,
        );
        let stdout = child
            .0
            .stdout
            .take()
            .ok_or_else(|| failure("missing stdout pipe".into()))?;
        let stderr = child
            .0
            .stderr
            .take()
            .ok_or_else(|| failure("missing stderr pipe".into()))?;
        let output = thread::Builder::new().spawn_scoped(scope, move || {
            let mut bytes = Vec::new();
            stdout.take(4 * 1024 * 1024).read_to_end(&mut bytes)?;
            Ok::<_, io::Error>(bytes)
        })?;
        let diagnostics = thread::Builder::new().spawn_scoped(scope, || {
            let mut errors = String::new();
            let mut previous = None;
            for line in BufReader::new(stderr).lines() {
                let line = line?;
                if let Some(timestamp) = line.strip_prefix("out_time_us=") {
                    if let Ok(timestamp) = timestamp.parse::<i64>()
                        && previous != Some(timestamp)
                    {
                        progress.fetch_add(1, Ordering::Relaxed);
                        previous = Some(timestamp);
                    }
                } else if !line.contains('=') && errors.len() < 16_384 {
                    errors.push_str(&line);
                    errors.push('\n');
                }
            }
            Ok::<_, io::Error>(errors)
        })?;
        let mut reported = 0;
        let status = loop {
            check_stop(ctx)?;
            let current = progress.load(Ordering::Relaxed);
            if current != reported {
                ctx.progress();
                reported = current;
            }
            if let Some(status) = child.0.try_wait()? {
                break status;
            }
            thread::sleep(Duration::from_millis(10));
        };
        let bytes = output
            .join()
            .map_err(|_| failure("stdout reader failed".into()))??;
        let errors = diagnostics
            .join()
            .map_err(|_| failure("stderr reader failed".into()))??;
        if progress.load(Ordering::Relaxed) != reported {
            ctx.progress();
        }
        if !status.success() {
            return Err(failure(format!("{status}: {}", errors.trim())));
        }
        Ok(bytes)
    })
}
