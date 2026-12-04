use super::{Error, Response, jobs::Temp};
use au_core::Ctx;
use std::io::{self, Read, Seek};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub fn start(
    ffmpeg: &str,
    camera: &Path,
    length_ms: Option<u64>,
    output: &Temp,
    diagnostics: &Temp,
) -> io::Result<Child> {
    let mut command = Command::new(ffmpeg);
    command
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "video4linux2",
            "-i",
        ])
        .arg(camera)
        .args(["-map", "0:v:0", "-an", "-flush_packets", "1"]);
    if let Some(ms) = length_ms {
        command.args([
            "-t",
            &format!("{}.{:03}", ms / 1_000, ms % 1_000),
            "-c:v",
            "mpeg4",
            "-f",
            "mp4",
        ]);
    } else {
        command.args([
            "-frames:v",
            "1",
            "-c:v",
            "mjpeg",
            "-f",
            "image2",
            "-update",
            "1",
        ]);
    }
    command
        .arg(&output.path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(diagnostics.file.try_clone()?)
        .spawn()
}

pub fn wait(
    mut child: Child,
    limit: Duration,
    output: &Temp,
    mut diagnostics: Temp,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Error> {
    let start = Instant::now();
    let mut last_size = 0;
    let result = loop {
        let step = (|| {
            if ctx.stopping() {
                return Err(Error::Stopped);
            }
            let size = output.file.metadata()?.len();
            if size != last_size {
                ctx.progress();
                last_size = size;
            }
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    diagnostics.file.rewind()?;
                    let mut bytes = Vec::new();
                    (&mut diagnostics.file)
                        .take(8_192)
                        .read_to_end(&mut bytes)?;
                    return Err(Error::ToolFailed {
                        status,
                        detail: String::from_utf8_lossy(&bytes).trim().into(),
                    });
                }
                if output.file.metadata()?.len() == 0 {
                    return Err(Error::EmptyCapture);
                }
                return Ok(true);
            }
            if start.elapsed() >= limit {
                return Err(Error::TimedOut);
            }
            Ok(false)
        })();
        match step {
            Ok(true) => break Ok(()),
            Err(error) => break Err(error),
            Ok(false) => thread::sleep(Duration::from_millis(25)),
        }
    };
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
