use super::{Ctx, Error, Level, Request, Response, check_stopping, setting};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Seek};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;
use tempfile::TempPath;

pub(super) struct Programs {
    qpdf: String,
    pdftk: String,
    img2pdf: String,
    calibre: String,
}

pub(super) struct Plan {
    program: String,
    args: Vec<OsString>,
    mode: Mode,
    pub output: String,
    extension: String,
}

enum Mode {
    Pdf,
    Form,
    Ebook,
}

impl Programs {
    pub fn read(ctx: &dyn Ctx<Response>) -> Result<Self, Error> {
        Ok(Self {
            qpdf: setting(ctx, "qpdf_path", "qpdf")?,
            pdftk: setting(ctx, "pdftk_path", "pdftk")?,
            img2pdf: setting(ctx, "img2pdf_path", "img2pdf")?,
            calibre: setting(ctx, "ebook_convert_path", "ebook-convert")?,
        })
    }

    pub fn plan(self, request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Plan, Error> {
        let (program, args, output, mode) = match request {
            Request::Split {
                input,
                pages,
                output,
            } => {
                if !pages.split(',').all(page_range) {
                    return Err(Error::InvalidRequest(
                        "use positive page numbers or ranges such as 1-3,5",
                    ));
                }
                let args = vec![
                    "--empty".into(),
                    "--pages".into(),
                    source(&input, ctx)?,
                    pages.into(),
                    "--".into(),
                ];
                (self.qpdf, args, output, Mode::Pdf)
            }
            Request::Join { inputs, output } => {
                if inputs.len() < 2 {
                    return Err(Error::InvalidRequest("join needs at least two PDFs"));
                }
                let mut args = vec!["--empty".into(), "--pages".into()];
                for input in inputs {
                    args.push(source(&input, ctx)?);
                }
                args.push("--".into());
                (self.qpdf, args, output, Mode::Pdf)
            }
            Request::Fill {
                input,
                fields,
                output,
            } => {
                let args = vec![
                    source(&input, ctx)?,
                    "fill_form".into(),
                    source(&fields, ctx)?,
                    "output".into(),
                ];
                (self.pdftk, args, output, Mode::Form)
            }
            Request::ImagesToPdf { images, output } => {
                if images.is_empty() {
                    return Err(Error::InvalidRequest(
                        "images-to-pdf needs at least one image",
                    ));
                }
                let mut args = Vec::new();
                for image in images {
                    args.push(source(&image, ctx)?);
                }
                args.push("--output".into());
                (self.img2pdf, args, output, Mode::Pdf)
            }
            Request::ConvertEbook { input, output } => {
                let format = extension(&input)?;
                if format == extension(Path::new(&output))? {
                    return Err(Error::InvalidRequest("select a different ebook format"));
                }
                (
                    self.calibre,
                    vec![source(&input, ctx)?],
                    output,
                    Mode::Ebook,
                )
            }
        };
        if super::jobs::is_temp(&output) || output.contains(['/', '\0']) {
            return Err(Error::InvalidRequest(
                "output must be a new file name in the output folder",
            ));
        }
        let extension = extension(Path::new(&output))?;
        if !matches!(mode, Mode::Ebook) && extension != "pdf" {
            return Err(Error::InvalidRequest("output must have a .pdf extension"));
        }
        Ok(Plan {
            program,
            args,
            mode,
            output,
            extension,
        })
    }
}

fn extension(path: &Path) -> Result<String, Error> {
    path.extension()
        .and_then(|extension| extension.to_str())
        .filter(|extension| {
            !extension.is_empty() && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
        .map(str::to_ascii_lowercase)
        .ok_or(Error::InvalidRequest(
            "a document format must be given by the file extension",
        ))
}

fn page_range(range: &str) -> bool {
    let page = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|byte| byte.is_ascii_digit())
            && part.parse::<u64>().is_ok_and(|number| number > 0)
    };
    match range.split_once('-') {
        Some((start, end)) => page(start) && page(end),
        None => page(range),
    }
}

fn source(path: &Path, ctx: &mut dyn Ctx<Response>) -> Result<OsString, Error> {
    check_stopping(ctx)?;
    let path = std::path::absolute(path)?;
    if !fs::metadata(&path)?.is_file() {
        return Err(Error::InvalidRequest("input must be a regular file"));
    }
    File::open(&path)?;
    ctx.progress();
    Ok(path.into_os_string())
}

pub(super) fn convert(
    plan: Plan,
    data: &Path,
    output: &Path,
    ctx: &mut dyn Ctx<Response>,
) -> Result<TempPath, Error> {
    let temp = tempfile::Builder::new()
        .prefix(&format!(".{}.tmp-", plan.output))
        .suffix(&format!(".{}", plan.extension))
        .tempfile_in(output)?
        .into_temp_path();
    let mut diagnostics = tempfile::tempfile_in(data)?;
    let mut command = Command::new(&plan.program);
    command
        .args(plan.args)
        .arg(&temp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(diagnostics.try_clone()?);
    match plan.mode {
        Mode::Form => {
            command.arg("dont_ask");
        }
        Mode::Ebook => {
            command
                .env("CALIBRE_CONFIG_DIRECTORY", data.join("calibre-config"))
                .env("CALIBRE_CACHE_DIRECTORY", data.join("calibre-cache"));
        }
        Mode::Pdf => {}
    }

    check_stopping(ctx)?;
    let mut child = command.spawn().map_err(|error| Error::Tool {
        program: plan.program.clone(),
        detail: error.to_string(),
    })?;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if !ctx.stopping() => thread::sleep(Duration::from_millis(25)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                result?;
                return Err(Error::Stopped);
            }
        }
    };
    check_stopping(ctx)?;
    if !status.success() {
        diagnostics.rewind()?;
        let mut detail = Vec::new();
        diagnostics.take(8192).read_to_end(&mut detail)?;
        let message = String::from_utf8_lossy(&detail);
        let detail = format!("{status}: {}", message.trim());
        ctx.log(Level::Yellow, &format!("{} failed: {detail}", plan.program));
        return Err(Error::Tool {
            program: plan.program,
            detail,
        });
    }

    let metadata = fs::symlink_metadata(&temp)?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(Error::Tool {
            program: plan.program,
            detail: "no regular output document was written".into(),
        });
    }
    File::open(&temp)?.sync_all()?;
    ctx.progress();
    Ok(temp)
}
