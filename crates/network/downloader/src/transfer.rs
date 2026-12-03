use super::*;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use ureq::ResponseExt;
use ureq::http::{HeaderMap, header};

type HttpResponse = ureq::http::Response<ureq::Body>;

pub(super) struct Failure {
    pub reason: String,
    pub retry: bool,
}

impl Failure {
    fn retry(reason: impl fmt::Display) -> Self {
        Self {
            reason: reason.to_string(),
            retry: true,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Validator {
    uri: String,
    etag: String,
}

pub(super) struct Part {
    pub path: PathBuf,
    validator_path: PathBuf,
}

impl Part {
    pub fn new(folder: &Path, uri: &Uri) -> Self {
        let path = files::part_path(folder, &fingerprint(&uri.to_string()));
        let validator_path = files::validator_path(&path);
        Self {
            path,
            validator_path,
        }
    }

    pub fn fetch(
        &self,
        agent: &ureq::Agent,
        uri: &Uri,
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<Result<(), Failure>, Error> {
        let length = files::regular_file(&self.path)?.map_or(0, |metadata| metadata.len());
        let validator = if length == 0 {
            None
        } else {
            files::read_record::<Validator>(&self.validator_path)?
        };
        let mut request = agent
            .get(uri.clone())
            .header(header::ACCEPT_ENCODING, "identity");
        if let Some(validator) = &validator {
            request = request
                .header(header::RANGE, format!("bytes={length}-"))
                .header(header::IF_RANGE, &validator.etag);
        }
        let mut response = match request.call() {
            Ok(response) => response,
            Err(error) => return Ok(Err(Failure::retry(error))),
        };
        ctx.progress();
        check_stop(ctx)?;
        match response.status().as_u16() {
            200 => {
                let mut file = self.restart(&response)?;
                let expected = response.body().content_length();
                copy(&mut response, &mut file, 0, expected, ctx)
            }
            206 => {
                let Some(validator) = validator else {
                    return Ok(Err(Failure {
                        reason: "unexpected partial response".into(),
                        retry: false,
                    }));
                };
                let Some((start, end, total)) = response_range(response.headers()) else {
                    return self.reset("invalid Content-Range");
                };
                let expected = end - start + 1;
                if start != length
                    || response.get_uri() != validator.uri.as_str()
                    || response.headers().contains_key(header::ETAG)
                        && strong_etag(response.headers()) != Some(&validator.etag)
                    || response
                        .body()
                        .content_length()
                        .is_some_and(|length| length != expected)
                {
                    return self.reset("partial response does not match the retained file");
                }
                let mut file = OpenOptions::new().append(true).open(&self.path)?;
                ctx.log(Level::Info, &format!("Resumed download at byte {length}"));
                let result = copy(&mut response, &mut file, length, Some(expected), ctx)?;
                if result.is_ok() && end + 1 != total {
                    return Ok(Err(Failure::retry(
                        "server returned only part of the requested range",
                    )));
                }
                Ok(result)
            }
            416 if validator.is_some() => self.reset("server rejected the retained byte range"),
            status => Ok(Err(Failure {
                reason: format!("HTTP {status}"),
                retry: matches!(status, 408 | 425 | 429 | 500..=599),
            })),
        }
    }

    fn restart(&self, response: &HttpResponse) -> Result<File, Error> {
        // Discard the old validator before truncating the old representation.
        // A crash between these operations leaves a part that will restart.
        files::remove(&self.validator_path)?;
        let folder = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("invalid part path"))?;
        files::sync_dir(folder)?;
        let file = File::create(&self.path)?;
        file.sync_all()?;
        if let Some(etag) = strong_etag(response.headers()) {
            files::write_record(
                &self.validator_path,
                &Validator {
                    uri: response.get_uri().to_string(),
                    etag: etag.into(),
                },
            )?;
            files::sync_dir(folder)?;
        }
        Ok(file)
    }

    fn reset(&self, reason: &str) -> Result<Result<(), Failure>, Error> {
        files::remove(&self.validator_path)?;
        Ok(Err(Failure::retry(reason)))
    }
}

fn strong_etag(headers: &HeaderMap) -> Option<&str> {
    let etag = headers.get(header::ETAG)?.to_str().ok()?;
    let tag = etag.strip_prefix('"')?.strip_suffix('"')?;
    tag.bytes()
        .all(|byte| byte == b'!' || (b'#'..=b'~').contains(&byte))
        .then_some(etag)
}

fn response_range(headers: &HeaderMap) -> Option<(u64, u64, u64)> {
    let value = headers.get(header::CONTENT_RANGE)?.to_str().ok()?;
    let (range, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let (start, end, total) = (start.parse().ok()?, end.parse().ok()?, total.parse().ok()?);
    (start <= end && end < total).then_some((start, end, total))
}

fn copy(
    response: &mut HttpResponse,
    file: &mut File,
    offset: u64,
    expected: Option<u64>,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Result<(), Failure>, Error> {
    let mut reader = response.body_mut().as_reader();
    let mut buffer = [0; 64 * 1024];
    let mut received = 0u64;
    let result = loop {
        if ctx.stopping() {
            break Err(Error::Stopped);
        }
        match reader.read(&mut buffer) {
            Ok(0) if expected.is_none_or(|length| length == received) => break Ok(Ok(())),
            Ok(0) => {
                break Ok(Err(Failure::retry(
                    "response ended before all bytes arrived",
                )));
            }
            Ok(count) => {
                let Some(next) = received
                    .checked_add(count as u64)
                    .filter(|&size| offset.checked_add(size).is_some())
                    .filter(|&size| expected.is_none_or(|limit| size <= limit))
                else {
                    file.set_len(offset)?;
                    break Ok(Err(Failure::retry("response exceeded its declared range")));
                };
                file.write_all(&buffer[..count])?;
                received = next;
                ctx.progress();
            }
            Err(error) => break Ok(Err(Failure::retry(error))),
        }
    };
    file.sync_all()?;
    check_stop(ctx)?;
    result
}
