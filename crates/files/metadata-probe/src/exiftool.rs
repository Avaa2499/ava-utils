use super::{Error, FileReport, Response};
use au_core::Ctx;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

type Tags = BTreeMap<String, Value>;
const MAX_OUTPUT: u64 = 8 * 1024 * 1024;
const TIME_LIMIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(10);

pub(super) enum Outcome {
    Read(Tags),
    Unreadable(String),
    Stopped,
}

pub(super) fn read(tool: &str, input: &Path, ctx: &dyn Ctx<Response>) -> Result<Outcome, Error> {
    // Fast mode skips payload scans. It can still seek to header blocks
    // after the media data, such as a QuickTime movie's moov atom.
    let mut child = Command::new(tool)
        .args([
            "-config",
            "",
            "-fast",
            "-j",
            "-G1:4",
            "-a",
            "-n",
            "-struct",
            "-x",
            "System:all",
            "--",
        ])
        .arg(input)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(Error::StartTool)?;

    let result = (|| {
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing ExifTool output"))?;
        let reader = thread::Builder::new().spawn(move || {
            let mut bytes = Vec::new();
            stdout.take(MAX_OUTPUT + 1).read_to_end(&mut bytes)?;
            Ok::<_, io::Error>(bytes)
        })?;
        let start = Instant::now();
        loop {
            if ctx.stopping() {
                return Ok(Outcome::Stopped);
            }
            if let Some(status) = child.try_wait()?
                && reader.is_finished()
            {
                let bytes = reader
                    .join()
                    .map_err(|_| io::Error::other("ExifTool output reader failed"))??;
                if bytes.len() as u64 > MAX_OUTPUT {
                    return Ok(Outcome::Unreadable("ExifTool output exceeds 8 MiB".into()));
                }
                return match serde_json::from_slice::<[Tags; 1]>(&bytes) {
                    Ok([tags]) if status.success() || tag(&tags, "Error").is_some() => {
                        Ok(Outcome::Read(tags))
                    }
                    _ if !status.success() => {
                        Ok(Outcome::Unreadable(format!("ExifTool failed: {status}")))
                    }
                    _ => Ok(Outcome::Unreadable("invalid ExifTool JSON output".into())),
                };
            }
            if start.elapsed() >= TIME_LIMIT {
                return Ok(Outcome::Unreadable("ExifTool timed out".into()));
            }
            thread::sleep(POLL);
        }
    })();
    // Reap the child on all paths, including early stop and reader errors.
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
    Ok(result.unwrap_or_else(|error: io::Error| Outcome::Unreadable(error.to_string())))
}

pub(super) fn describe(report: &mut FileReport, mut tags: Tags) {
    report.unreadable = tag(&tags, "Error")
        .or_else(|| tag(&tags, "Warning"))
        .map(str::to_owned);
    let extension = tag(&tags, "FileTypeExtension");
    if let Some(kind) = tag(&tags, "FileType").filter(|kind| !kind.is_empty() && *kind != "Unknown")
    {
        report.file_type = Some(kind.to_owned());
        report.mime_type = tag(&tags, "MIMEType").map(str::to_owned);
        report.extension_mismatch = report.path.extension().is_some_and(|suffix| {
            let suffix = suffix.to_string_lossy();
            !suffix.eq_ignore_ascii_case(kind)
                && !extension.is_some_and(|ext| suffix.eq_ignore_ascii_case(ext))
                && !extension_alias(kind, &suffix)
        });
    } else if report.unreadable.is_none() {
        report.unreadable = Some("unrecognized file header".into());
    }
    report.date_taken_ms = date_taken_ms(&tags);

    tags.retain(|key, _| {
        let name = key.rsplit(':').next().unwrap_or(key);
        !(key == "SourceFile"
            || key.starts_with("ExifTool:")
            || (key.starts_with("File:")
                && matches!(
                    name,
                    "FileType" | "FileTypeExtension" | "MIMEType" | "Error" | "Warning"
                )))
    });
    report.tags = tags;
}

fn tag<'a>(tags: &'a Tags, name: &str) -> Option<&'a str> {
    // ExifTool's diagnostics and type fields are in its own groups, not XMP.
    tags.get(&format!("File:{name}"))
        .or_else(|| tags.get(&format!("ExifTool:{name}")))
        .and_then(Value::as_str)
}

fn extension_alias(kind: &str, suffix: &str) -> bool {
    let aliases: &[&str] = match kind {
        "JPEG" => &["jpe", "jfif", "jif"],
        "TIFF" => &["tif"],
        "MPEG" => &["mpg", "mpe", "mpv", "m2v"],
        "Matroska" | "MKV" => &["mka", "mks", "mk3d"],
        "OGG" => &["oga", "ogv", "ogx", "opus", "spx"],
        "QuickTime" | "MOV" => &["qt"],
        "WAV" => &["wave"],
        _ => &[],
    };
    aliases
        .iter()
        .any(|alias| suffix.eq_ignore_ascii_case(alias))
}

fn date_taken_ms(tags: &Tags) -> Option<i64> {
    if let Some(time) = tags
        .get("Composite:SubSecDateTimeOriginal")
        .and_then(Value::as_str)
        && let Some(ms) = timestamp(time, None)
    {
        return Some(ms);
    }
    let time = tags.get("ExifIFD:DateTimeOriginal")?.as_str()?;
    let offset = tags
        .get("ExifIFD:OffsetTimeOriginal")
        .and_then(Value::as_str);
    timestamp(time, offset)
}

fn timestamp(exif: &str, offset: Option<&str>) -> Option<i64> {
    let (date, time) = exif.split_once(' ')?;
    let date = date.replace(':', "-");
    let time = format!("{date}T{time}{}", offset.unwrap_or_default());
    time.parse::<jiff::Timestamp>()
        .ok()
        .map(|time| time.as_millisecond())
}
