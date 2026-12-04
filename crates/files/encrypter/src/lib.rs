//! Encrypt and decrypt files using passphrase-protected age streams.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::iter;
use std::path::PathBuf;
use std::time::Duration;

use age::secrecy::SecretString;
use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};

mod jobs;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Encrypt {
        file: PathBuf,
        #[serde(with = "secret")]
        passphrase: SecretString,
    },
    Decrypt {
        file: PathBuf,
        #[serde(with = "secret")]
        passphrase: SecretString,
    },
}

mod secret {
    use age::secrecy::{ExposeSecret, SecretString};
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        secret: &SecretString,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(secret.expose_secret())
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<SecretString, D::Error> {
        String::deserialize(deserializer).map(SecretString::from)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub file: PathBuf,
}

#[derive(Debug)]
pub enum Error {
    InvalidRetention(String),
    EmptyPassphrase,
    NotAFile(PathBuf),
    Stopped,
    InvalidRecord(serde_json::Error),
    Decrypt(age::DecryptError),
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRetention(value) => write!(f, "invalid job_memory_days: {value:?}"),
            Self::EmptyPassphrase => f.write_str("passphrase is empty"),
            Self::NotAFile(file) => write!(f, "expected a regular file: {}", file.display()),
            Self::Stopped => f.write_str("encrypter stopped"),
            Self::InvalidRecord(error) => write!(f, "invalid job record: {error}"),
            Self::Decrypt(error) => write!(f, "decryption failed: {error}"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidRecord(error) => Some(error),
            Self::Decrypt(error) => Some(error),
            Self::Io(error) => Some(error),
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
    use age::secrecy::ExposeSecret;

    let days = ctx.setting("job_memory_days").unwrap_or_else(|| "7".into());
    let retention = days
        .parse::<u64>()
        .ok()
        .and_then(|days| days.checked_mul(86_400))
        .map(Duration::from_secs)
        .ok_or(Error::InvalidRetention(days))?;
    let (file, passphrase, encrypt) = match request {
        Request::Encrypt { file, passphrase } => (file, passphrase, true),
        Request::Decrypt { file, passphrase } => (file, passphrase, false),
    };

    let jobs = jobs::Jobs::open(ctx, retention, &file)?;
    if let Some(response) = jobs.reply()? {
        return Ok(response);
    }
    check_stop(ctx)?;
    if passphrase.expose_secret().is_empty() {
        return Err(Error::EmptyPassphrase);
    }
    let input = (|| {
        if !fs::metadata(&file)?.is_file() {
            return Err(Error::NotAFile(file));
        }
        Ok(File::open(&file)?)
    })()
    .inspect_err(|error| ctx.log(Level::Yellow, &format!("Cannot read input: {error}")))?;

    let extension = if encrypt { "age" } else { "plain" };
    let (response, mut staged) = jobs.stage(extension)?;
    ctx.progress();
    if encrypt {
        let recipient = age::scrypt::Recipient::new(passphrase);
        let encryptor =
            age::Encryptor::with_recipients(iter::once(&recipient as &dyn age::Recipient))
                .map_err(io::Error::other)?;
        let mut stream = encryptor.wrap_output(staged.as_file_mut())?;
        copy_chunks(input, &mut stream, ctx)?;
        stream.finish()?;
    } else {
        let identity = age::scrypt::Identity::new(passphrase);
        let decryptor = age::Decryptor::new(input).map_err(Error::Decrypt)?;
        let stream = decryptor
            .decrypt(iter::once(&identity as &dyn age::Identity))
            .map_err(Error::Decrypt)?;
        copy_chunks(stream, staged.as_file_mut(), ctx)?;
    }
    check_stop(ctx)?;
    jobs.publish(&response, staged)?;
    if encrypt {
        ctx.log(
            Level::Info,
            "Encrypted a new copy. Losing the passphrase permanently locks this copy.",
        );
    } else {
        ctx.log(Level::Info, "Decrypted a new copy.");
    }
    Ok(response)
}

fn check_stop(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    Ok(())
}

fn copy_chunks(
    mut input: impl Read,
    mut output: impl Write,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Error> {
    let mut buffer = vec![0; 64 * 1024];
    loop {
        check_stop(ctx)?;
        let size = match input.read(&mut buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if size == 0 {
            return Ok(());
        }
        output.write_all(&buffer[..size])?;
        ctx.progress();
    }
}
