use super::{Ctx, Error, Response, warn};
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::thread;
use std::time::Duration;

// Select every frame to compute its picture-change score. The metadata filter
// reports both the presentation timestamp in milliseconds and the score.
const FILTER: &str = r"settb=1/1000,select='gte(scene,0)',metadata=mode=print:key=lavfi.scene_score:file='pipe\:1':direct=1";
const POLL: Duration = Duration::from_millis(50);

pub(super) fn detect(
    ffmpeg: &str,
    video: &Path,
    threshold: f64,
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
) -> Result<(), Error> {
    let mut child = Command::new(ffmpeg)
        .args([
            "-nostdin",
            "-hide_banner",
            "-nostats",
            "-loglevel",
            "level+warning",
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(video)
        .args([
            "-map",
            "0:V:0",
            "-vf",
            FILTER,
            "-fps_mode",
            "passthrough",
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| io::Error::new(error.kind(), format!("start {ffmpeg:?}: {error}")))?;
    let result = collect(&mut child, threshold, ctx, response);
    if result.is_err() || response.stopped {
        let _ = child.kill();
    }
    // Reap the child on every path, including cancellation and parser errors.
    let status = child.wait();
    result?;
    status?;
    Ok(())
}

enum Line {
    Frame(String),
    Diagnostic(String),
}

fn reader(
    stream: impl Read + Send + 'static,
    send: SyncSender<io::Result<Line>>,
    wrap: fn(String) -> Line,
) -> io::Result<()> {
    thread::Builder::new().spawn(move || {
        let mut stream = BufReader::new(stream);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            let line = match stream.read_until(b'\n', &mut bytes) {
                Ok(0) => break,
                Ok(_) => Ok(wrap(String::from_utf8_lossy(&bytes).trim().to_owned())),
                Err(error) => {
                    let _ = send.send(Err(error));
                    break;
                }
            };
            if send.send(line).is_err() {
                break;
            }
        }
    })?;
    Ok(())
}

fn collect(
    child: &mut Child,
    threshold: f64,
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
) -> Result<(), Error> {
    let (send, lines) = sync_channel(32);
    let missing_pipe = || io::Error::other("FFmpeg output pipe missing");
    reader(
        child.stdout.take().ok_or_else(missing_pipe)?,
        send.clone(),
        Line::Frame,
    )?;
    reader(
        child.stderr.take().ok_or_else(missing_pipe)?,
        send,
        Line::Diagnostic,
    )?;
    let mut frame = FrameReader::default();
    let mut detail = String::from("no diagnostic output");
    let status = loop {
        if ctx.stopping() {
            response.stopped = true;
            return Ok(());
        }
        match lines.recv_timeout(POLL) {
            Ok(Ok(Line::Frame(line))) => frame.read(&line, threshold, ctx, response)?,
            Ok(Ok(Line::Diagnostic(line))) if line.contains("[warning]") => {
                warn(ctx, response, line);
            }
            Ok(Ok(Line::Diagnostic(line))) if !line.is_empty() => detail = line,
            Ok(Ok(_)) | Err(RecvTimeoutError::Timeout) => {}
            Ok(Err(error)) => return Err(error.into()),
            Err(RecvTimeoutError::Disconnected) => {
                if let Some(status) = child.try_wait()? {
                    break status;
                }
                thread::sleep(POLL);
            }
        }
    };
    if !status.success() {
        return Err(Error::ToolFailed { status, detail });
    }
    if frame.pending_pts.is_some() {
        return Err(Error::InvalidOutput("frame has no scene score".into()));
    }
    if response.scene_starts_ms.is_empty() {
        return Err(Error::NoFrames);
    }
    Ok(())
}

#[derive(Default)]
struct FrameReader {
    first_pts: Option<i64>,
    pending_pts: Option<i64>,
}

impl FrameReader {
    fn read(
        &mut self,
        line: &str,
        threshold: f64,
        ctx: &mut dyn Ctx<Response>,
        response: &mut Response,
    ) -> Result<(), Error> {
        let invalid = || Error::InvalidOutput(line.into());
        if let Some(score) = line.strip_prefix("lavfi.scene_score=") {
            let score = score
                .parse::<f64>()
                .ok()
                .filter(|score| (0.0..=1.0).contains(score))
                .ok_or_else(invalid)?;
            let pts = self.pending_pts.take().ok_or_else(invalid)?;
            let first = *self.first_pts.get_or_insert(pts);
            let starts = &mut response.scene_starts_ms;
            if starts.is_empty() {
                starts.push(0);
            } else if score > threshold && pts >= first {
                let offset = pts.abs_diff(first);
                if starts.last().is_some_and(|&last| offset > last) {
                    starts.push(offset);
                }
            }
            ctx.progress();
        } else if line.starts_with("frame:") && self.pending_pts.is_none() {
            self.pending_pts = Some(
                line.split_ascii_whitespace()
                    .find_map(|field| field.strip_prefix("pts:"))
                    .and_then(|value| value.parse().ok())
                    .ok_or_else(invalid)?,
            );
        } else {
            return Err(invalid());
        }
        Ok(())
    }
}
