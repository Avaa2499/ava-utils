use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use au_core::{Ctx, Level};
use mailparse::{DispositionType, MailAddr, MailHeaderMap, ParsedMail};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Parse { source: Source },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    Bytes(Vec<u8>),
    File(PathBuf),
}

/// All fields derived from the message, including names and warnings, are data.
/// A filename is only a label. It must not be used directly as a path.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub sender: Vec<Address>,
    pub recipients: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: Option<String>,
    pub date_ms: Option<i64>,
    pub body: String,
    pub attachments: Vec<Attachment>,
    pub warnings: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Address {
    pub name: Option<String>,
    pub address: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub filename: Option<String>,
    pub media_type: String,
    pub bytes: Vec<u8>,
    pub message: Option<Box<Response>>,
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Parse(mailparse::MailParseError),
    EmptyMessage,
    Stopped,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "cannot read mail or clean up temp files: {error}"),
            Self::Parse(error) => write!(f, "cannot parse mail: {error}"),
            Self::EmptyMessage => f.write_str("the raw message is empty"),
            Self::Stopped => f.write_str("mail parsing stopped"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Parse(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let Request::Parse { source } = request;
    let mut warnings = Vec::new();
    let input = match &source {
        Source::File(path) => ctx.data_dir().join(path).canonicalize().ok(),
        Source::Bytes(_) => None,
    };
    clean_temps(ctx, input.as_deref(), &mut warnings)?;
    check_stopping(ctx)?;
    let bytes = match source {
        Source::Bytes(bytes) => bytes,
        Source::File(path) => {
            let path = ctx.data_dir().join(path);
            if !fs::metadata(&path)?.is_file() {
                return Err(
                    io::Error::new(io::ErrorKind::InvalidInput, "expected a message file").into(),
                );
            }
            let mut file = File::open(path)?;
            let mut bytes = Vec::new();
            let mut chunk = [0; 64 * 1024];
            loop {
                check_stopping(ctx)?;
                let read = file.read(&mut chunk)?;
                if read == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..read]);
                ctx.progress();
            }
            bytes
        }
    };
    let mut parsed = parse_message(&bytes, 0, ctx)?;
    parsed.warnings.splice(..0, warnings);
    Ok(parsed)
}

fn check_stopping(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    Ok(())
}

fn warn(ctx: &mut dyn Ctx<Response>, warnings: &mut Vec<String>, message: &str) {
    ctx.log(Level::Yellow, message);
    warnings.push(message.into());
}

fn clean_temps(
    ctx: &mut dyn Ctx<Response>,
    input: Option<&Path>,
    warnings: &mut Vec<String>,
) -> io::Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(ctx.data_dir())? {
        ctx.progress();
        let result = (|| {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let is_temp = name
                .strip_prefix('.')
                .and_then(|name| name.split_once(".tmp-"))
                .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
            if is_temp
                && entry.file_type()?.is_file()
                && now
                    .duration_since(entry.metadata()?.modified()?)
                    .is_ok_and(|age| age > Duration::from_secs(3600))
                && (input.is_none() || input != Some(entry.path().canonicalize()?.as_path()))
            {
                fs::remove_file(entry.path())?;
                ctx.log(Level::Info, &format!("Removed old temp file {name:?}"));
            }
            Ok::<_, io::Error>(())
        })();
        if let Err(error) = result
            && error.kind() != io::ErrorKind::NotFound
        {
            warn(
                ctx,
                warnings,
                &format!("Could not check or remove a temp file: {error}"),
            );
        }
        if ctx.stopping() {
            break;
        }
    }
    Ok(())
}

fn parse_message(
    mut bytes: &[u8],
    depth: u8,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    check_stopping(ctx)?;
    if bytes.is_empty() {
        return Err(Error::EmptyMessage);
    }

    let mut result = Response::default();
    // A continuation before the first header has no field to continue.
    let original = bytes;
    while matches!(bytes.first(), Some(b' ' | b'\t')) {
        bytes = bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(&[], |end| &bytes[end + 1..]);
    }
    if bytes.len() != original.len() {
        warn(
            ctx,
            &mut result.warnings,
            "Skipped orphaned header continuation",
        );
    }
    let mail = mailparse::parse_mail(bytes).map_err(Error::Parse)?;
    let headers = &mail.headers;
    result.sender = addresses(headers, "From", ctx, &mut result.warnings);
    result.recipients = addresses(headers, "To", ctx, &mut result.warnings);
    result.cc = addresses(headers, "Cc", ctx, &mut result.warnings);
    result.bcc = addresses(headers, "Bcc", ctx, &mut result.warnings);
    result.subject = headers.get_first_value("Subject");
    if let Some(date) = headers.get_first_value("Date") {
        match jiff::fmt::rfc2822::DateTimeParser::new().parse_timestamp(date) {
            Ok(timestamp) => result.date_ms = Some(timestamp.as_millisecond()),
            Err(_) => warn(ctx, &mut result.warnings, "Skipped malformed Date header"),
        }
    }
    result.body = collect(&mail, depth, &mut result, ctx)?.text;
    check_stopping(ctx)?;
    Ok(result)
}

fn addresses(
    headers: &[mailparse::MailHeader<'_>],
    field: &str,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) -> Vec<Address> {
    let mut addresses = Vec::new();
    for header in headers.get_all_headers(field) {
        match mailparse::addrparse_header(header) {
            Ok(mut list) => {
                for address in list.drain(..) {
                    match address {
                        MailAddr::Single(address) => addresses.push(address.into()),
                        MailAddr::Group(group) => {
                            addresses.extend(group.addrs.into_iter().map(Address::from))
                        }
                    }
                }
            }
            Err(_) => warn(ctx, warnings, &format!("Skipped malformed {field} header")),
        }
    }
    addresses
}

impl From<mailparse::SingleInfo> for Address {
    fn from(address: mailparse::SingleInfo) -> Self {
        Self {
            name: address.display_name,
            address: address.addr,
        }
    }
}

#[derive(Default)]
struct Body {
    text: String,
    plain: bool,
}

fn collect(
    part: &ParsedMail<'_>,
    depth: u8,
    result: &mut Response,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Body, Error> {
    check_stopping(ctx)?;
    ctx.progress();
    for header in &part.headers {
        if header.get_key_raw().is_empty()
            || !header
                .get_key_raw()
                .iter()
                .all(|&byte| byte.is_ascii_graphic() && byte != b':')
        {
            warn(ctx, &mut result.warnings, "Skipped malformed header line");
        }
    }

    let disposition = part.get_content_disposition();
    let filename = disposition
        .params
        .get("filename")
        .or_else(|| part.ctype.params.get("name"));
    let media_type = part.ctype.mimetype.as_str();
    if disposition.disposition == DispositionType::Attachment || filename.is_some() {
        attachment(part, filename.cloned(), depth, result, ctx)?;
        return Ok(Body::default());
    }
    if media_type.starts_with("multipart/") {
        if part.subparts.is_empty() {
            warn(
                ctx,
                &mut result.warnings,
                "Skipped multipart body with no readable parts",
            );
        }
        let mut body = Body::default();
        for child in &part.subparts {
            let next = collect(child, depth, result, ctx)?;
            if next.text.is_empty() {
                continue;
            }
            if media_type == "multipart/alternative" {
                if body.text.is_empty() || (next.plain && !body.plain) {
                    body = next;
                }
            } else {
                if !body.text.is_empty() {
                    body.text.push_str("\n\n");
                }
                body.text.push_str(&next.text);
                body.plain |= next.plain;
            }
        }
        return Ok(body);
    }

    if matches!(media_type, "text/plain" | "text/html") {
        let Ok(text) = part.get_body() else {
            warn(ctx, &mut result.warnings, "Skipped unreadable text body");
            return Ok(Body::default());
        };
        if media_type == "text/plain" {
            return Ok(Body { text, plain: true });
        }
        match html2text::config::plain_no_decorate().string_from_read(text.as_bytes(), 80) {
            Ok(text) => return Ok(Body { text, plain: false }),
            Err(_) => warn(ctx, &mut result.warnings, "Skipped unreadable HTML body"),
        }
    } else {
        attachment(part, None, depth, result, ctx)?;
    }
    Ok(Body::default())
}

fn attachment(
    part: &ParsedMail<'_>,
    filename: Option<String>,
    depth: u8,
    result: &mut Response,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Error> {
    let media_type = part.ctype.mimetype.as_str();
    let bytes = if media_type.starts_with("multipart/") {
        // The MIME parser exposes only the preamble through get_body_raw().
        let (_, body_start) = mailparse::parse_headers(part.raw_bytes).map_err(Error::Parse)?;
        part.raw_bytes[body_start..].to_vec()
    } else {
        match part.get_body_raw() {
            Ok(bytes) => bytes,
            Err(_) => {
                warn(ctx, &mut result.warnings, "Skipped unreadable attachment");
                return Ok(());
            }
        }
    };
    let message = if matches!(media_type, "message/rfc822" | "message/global") {
        // Bound both stack use and the copies of an embedded message's raw bytes.
        if depth >= 16 {
            warn(
                ctx,
                &mut result.warnings,
                "Skipped parsing an email nested more than 16 levels deep",
            );
            None
        } else {
            match parse_message(&bytes, depth + 1, ctx) {
                Ok(message) => Some(Box::new(message)),
                Err(Error::Stopped) => return Err(Error::Stopped),
                Err(_) => {
                    warn(ctx, &mut result.warnings, "Could not parse attached email");
                    None
                }
            }
        }
    } else {
        None
    };
    result.attachments.push(Attachment {
        filename,
        media_type: media_type.into(),
        bytes,
        message,
    });
    Ok(())
}
