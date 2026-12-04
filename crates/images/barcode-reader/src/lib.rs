//! Read barcode contents as untrusted text.

use au_core::{Ctx, Level};
use image::{ImageError, ImageReader, Limits};
use rxing::{Exceptions, helpers::detect_multiple_in_luma};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Read { path: PathBuf },
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub codes: Vec<Code>,
    pub stopped: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Code {
    pub format: String,
    pub text: String,
}

#[derive(Debug)]
pub enum Error {
    Cleanup(io::Error),
    Image { path: PathBuf, source: ImageError },
    Decode(Exceptions),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cleanup(error) => write!(f, "cannot clear old temp files: {error}"),
            Self::Image { path, source } => {
                write!(f, "cannot read image {}: {source}", path.display())
            }
            Self::Decode(error) => write!(f, "cannot read barcodes: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Cleanup(error) => Some(error),
            Self::Image { source, .. } => Some(source),
            Self::Decode(error) => Some(error),
        }
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    remove_old_temps(ctx).map_err(Error::Cleanup)?;
    let mut response = Response::default();
    if ctx.stopping() {
        response.stopped = true;
        return Ok(response);
    }
    let Request::Read { path } = request;
    let image = load(&path).map_err(|source| Error::Image { path, source })?;
    ctx.progress();
    if ctx.stopping() {
        response.stopped = true;
        return Ok(response);
    }
    let (width, height) = image.dimensions();
    let codes = match detect_multiple_in_luma(image.into_raw(), width, height) {
        Ok(codes) => codes,
        Err(Exceptions::NotFoundException(_)) => Vec::new(),
        Err(error) => return Err(Error::Decode(error)),
    };
    for code in codes {
        if ctx.stopping() {
            response.stopped = true;
            break;
        }
        response.codes.push(Code {
            format: code.getBarcodeFormat().to_string(),
            text: code.getText().to_owned(),
        });
        ctx.progress();
    }
    response.stopped |= ctx.stopping();
    Ok(response)
}

fn load(path: &Path) -> Result<image::GrayImage, ImageError> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "expected a regular file").into());
    }
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    reader.limits(limits);
    Ok(reader.decode()?.into_luma8())
}

fn remove_old_temps(ctx: &mut dyn Ctx<Response>) -> io::Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(ctx.data_dir())? {
        let entry = entry?;
        let name = entry.file_name();
        let is_temp = name
            .to_str()
            .and_then(|name| name.strip_prefix('.'))
            .and_then(|name| name.split_once(".tmp-"))
            .is_some_and(|(base, id)| !base.is_empty() && !id.is_empty());
        if is_temp
            && entry.file_type()?.is_file()
            && now
                .duration_since(entry.metadata()?.modified()?)
                .is_ok_and(|age| age > Duration::from_secs(3_600))
        {
            match fs::remove_file(entry.path()) {
                Ok(()) => ctx.log(Level::Info, &format!("Removed old temp file {name:?}")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        ctx.progress();
    }
    Ok(())
}
