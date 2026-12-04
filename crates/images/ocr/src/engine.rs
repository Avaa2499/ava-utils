use super::{Ctx, Error, Image, Response};
use std::fs::File;
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

pub(super) fn read(
    image: Image,
    tool: &str,
    language: &str,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Vec<u8>, Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    let (stdin, bytes) = match image {
        Image::File(path) => {
            if !path.metadata()?.is_file() {
                return Err(
                    io::Error::new(io::ErrorKind::InvalidInput, "expected an image file").into(),
                );
            }
            (Stdio::from(File::open(path)?), None)
        }
        Image::Bytes(bytes) => (Stdio::piped(), Some(bytes)),
    };

    let mut child = Command::new(tool)
        .args(["stdin", "stdout", "-l", language, "tsv"])
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| io::Error::new(error.kind(), format!("start {tool:?}: {error}")))?;

    // Drain both output pipes while writing input so large images and results cannot
    // fill a pipe and block the engine. The caller can check for stop while it waits.
    let output = thread::scope(|scope| {
        let result = (|| {
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("missing stdout pipe"))?;
            let stderr = child
                .stderr
                .take()
                .ok_or_else(|| io::Error::other("missing stderr pipe"))?;
            let stdout = thread::Builder::new().spawn_scoped(scope, || drain(stdout))?;
            let stderr = thread::Builder::new().spawn_scoped(scope, || drain(stderr))?;
            let writer = if let Some(bytes) = bytes {
                let mut stdin = child
                    .stdin
                    .take()
                    .ok_or_else(|| io::Error::other("missing stdin pipe"))?;
                Some(thread::Builder::new().spawn_scoped(scope, move || stdin.write_all(&bytes))?)
            } else {
                None
            };
            let status = loop {
                if ctx.stopping() {
                    return Err(Error::Stopped);
                }
                if let Some(status) = child.try_wait()? {
                    break status;
                }
                thread::sleep(Duration::from_millis(20));
            };
            let stderr = stderr
                .join()
                .map_err(|_| io::Error::other("stderr reader failed"))??;
            if !status.success() {
                return Err(Error::ToolFailed {
                    status,
                    stderr: String::from_utf8_lossy(&stderr).trim().into(),
                });
            }
            if let Some(writer) = writer {
                writer
                    .join()
                    .map_err(|_| io::Error::other("image writer failed"))??;
            }
            Ok(stdout
                .join()
                .map_err(|_| io::Error::other("stdout reader failed"))??)
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    })?;
    ctx.progress();
    Ok(output)
}

fn drain(mut pipe: impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    pipe.read_to_end(&mut bytes)?;
    Ok(bytes)
}
