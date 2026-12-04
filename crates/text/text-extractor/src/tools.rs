//! Run local format readers with a deadline and a bounded output pipe.

use super::{Error, Response, check_stop, step};
use au_core::Ctx;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const TIME_LIMIT: Duration = Duration::from_secs(120);
const OUTPUT_LIMIT: u64 = 64 * 1024 * 1024;

pub(super) struct Tools {
    pdftotext: String,
    pdfimages: String,
    antiword: String,
}

impl Tools {
    pub fn read_settings(ctx: &dyn Ctx<Response>) -> Result<Self, Error> {
        Ok(Self {
            pdftotext: setting(ctx, "pdftotext_path", "pdftotext")?,
            pdfimages: setting(ctx, "pdfimages_path", "pdfimages")?,
            antiword: setting(ctx, "antiword_path", "antiword")?,
        })
    }

    pub fn pdf_text(&self, path: &Path, ctx: &mut dyn Ctx<Response>) -> Result<String, Error> {
        let mut command = Command::new(&self.pdftotext);
        command
            .args(["-layout", "-enc", "UTF-8"])
            .arg(path)
            .arg("-");
        read(command, ctx)
    }

    pub fn pdf_has_images(&self, path: &Path, ctx: &mut dyn Ctx<Response>) -> Result<bool, Error> {
        let mut command = Command::new(&self.pdfimages);
        command.arg("-list").arg(path);
        let output = read(command, ctx)?;
        // The list has a header and divider. Image rows begin with a page number.
        Ok(output.lines().any(|line| {
            line.split_whitespace()
                .next()
                .is_some_and(|value| value.parse::<u64>().is_ok())
        }))
    }

    pub fn legacy_word(&self, path: &Path, ctx: &mut dyn Ctx<Response>) -> Result<String, Error> {
        let mut command = Command::new(&self.antiword);
        command.args(["-w", "0", "-m", "UTF-8.txt"]).arg(path);
        read(command, ctx)
    }
}

fn setting(ctx: &dyn Ctx<Response>, name: &'static str, default: &str) -> Result<String, Error> {
    let value = ctx.setting(name).unwrap_or_else(|| default.to_owned());
    if value.trim().is_empty() || value.contains('\0') {
        return Err(Error::InvalidSetting { name, value });
    }
    Ok(value)
}

fn read(mut command: Command, ctx: &mut dyn Ctx<Response>) -> Result<String, Error> {
    check_stop(ctx)?;
    let tool = command.get_program().to_string_lossy().into_owned();
    let fail = |reason: String| Error::ToolFailed {
        tool: tool.clone(),
        reason,
    };
    let mut child = command
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| fail(error.to_string()))?;

    let result = (|| {
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing stdout"))?;
        let reader = thread::Builder::new().spawn(move || {
            let mut bytes = Vec::new();
            stdout.take(OUTPUT_LIMIT + 1).read_to_end(&mut bytes)?;
            Ok::<_, io::Error>(bytes)
        })?;
        let start = Instant::now();
        loop {
            check_stop(ctx)?;
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    return Err(fail(format!("failed with {status}")));
                }
                if reader.is_finished() {
                    let bytes = reader
                        .join()
                        .map_err(|_| fail("output reader failed".into()))??;
                    if bytes.len() as u64 > OUTPUT_LIMIT {
                        return Err(fail("output exceeds 64 MiB".into()));
                    }
                    step(ctx)?;
                    return String::from_utf8(bytes).map_err(|error| fail(error.to_string()));
                }
            }
            if start.elapsed() >= TIME_LIMIT {
                return Err(fail("timed out".into()));
            }
            thread::sleep(Duration::from_millis(10));
        }
    })();
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
