//! Hash files and reuse digests while the source metadata stays the same.

use std::fmt;
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod cache;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Algorithm {
    Blake3,
    Sha256,
    Md5,
}

impl Algorithm {
    pub fn name(self) -> &'static str {
        match self {
            Self::Blake3 => "blake3",
            Self::Sha256 => "sha256",
            Self::Md5 => "md5",
        }
    }

    fn valid_digest(self, digest: &str) -> bool {
        let length = if self == Self::Md5 { 32 } else { 64 };
        digest.len() == length && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    }
}

impl std::str::FromStr for Algorithm {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Error> {
        match value {
            "blake3" => Ok(Self::Blake3),
            "sha256" => Ok(Self::Sha256),
            "md5" => Ok(Self::Md5),
            _ => Err(Error::InvalidAlgorithm(value.into())),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Hash {
        path: PathBuf,
        algorithm: Option<Algorithm>,
    },
    Verify {
        path: PathBuf,
        algorithm: Option<Algorithm>,
        expected: String,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Hash {
        algorithm: Algorithm,
        digest: String,
    },
    Verified {
        matches: bool,
    },
}

#[derive(Debug)]
pub enum Error {
    InvalidAlgorithm(String),
    InvalidExpected(Algorithm),
    NotRegularFile(PathBuf),
    OwnCache(PathBuf),
    FileChanged(PathBuf),
    Stopped,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAlgorithm(value) => {
                write!(f, "invalid algorithm {value:?}; use blake3, sha256, or md5")
            }
            Self::InvalidExpected(algorithm) => {
                write!(f, "invalid hexadecimal {} hash", algorithm.name())
            }
            Self::NotRegularFile(path) => write!(f, "expected a regular file: {}", path.display()),
            Self::OwnCache(path) => {
                write!(f, "cannot hash a hasher cache file: {}", path.display())
            }
            Self::FileChanged(path) => write!(f, "file changed during hashing: {}", path.display()),
            Self::Stopped => f.write_str("hashing stopped"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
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
    let data = ctx.data_dir().canonicalize()?;
    cache::clean(&data, ctx)?;
    let cache = data.join("cache");
    fs::create_dir_all(&cache)?;
    // Keep all cache writes inside the crate's data folder.
    if !fs::symlink_metadata(&cache)?.is_dir() {
        return Err(io::Error::other("hasher cache must be a directory").into());
    }
    cache::clean(&cache, ctx)?;

    let default = ctx
        .setting("algorithm")
        .as_deref()
        .unwrap_or("blake3")
        .parse()?;
    let (path, algorithm, expected) = match request {
        Request::Hash { path, algorithm } => (path, algorithm.unwrap_or(default), None),
        Request::Verify {
            path,
            algorithm,
            expected,
        } => (path, algorithm.unwrap_or(default), Some(expected)),
    };
    if expected
        .as_deref()
        .is_some_and(|value| !algorithm.valid_digest(value))
    {
        return Err(Error::InvalidExpected(algorithm));
    }

    let digest = match hash(&path, algorithm, &cache, ctx) {
        Ok(digest) => digest,
        Err(error) => {
            if !matches!(error, Error::Stopped) {
                ctx.log(
                    Level::Yellow,
                    &format!("Cannot hash {}: {error}", path.display()),
                );
            }
            return Err(error);
        }
    };
    Ok(match expected {
        Some(expected) => Response::Verified {
            matches: digest.eq_ignore_ascii_case(&expected),
        },
        None => Response::Hash { algorithm, digest },
    })
}

fn check_stop(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    Ok(())
}

fn hash(
    path: &Path,
    algorithm: Algorithm,
    folder: &Path,
    ctx: &mut dyn Ctx<Response>,
) -> Result<String, Error> {
    check_stop(ctx)?;
    let canonical = path.canonicalize()?;
    if canonical.starts_with(folder) {
        return Err(Error::OwnCache(canonical));
    }
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(Error::NotRegularFile(path.into()));
    }
    let identity = cache::Identity::from(&metadata);
    let key = blake3::hash(canonical.as_os_str().as_encoded_bytes());
    let target = folder.join(format!("{}-{key}.json", algorithm.name()));
    if let Some(digest) = cache::load(&target, &identity, algorithm, ctx) {
        check_identity(path, &identity, &fs::metadata(path)?)?;
        ctx.progress();
        return Ok(digest);
    }

    let mut file = File::open(path)?;
    check_identity(path, &identity, &file.metadata()?)?;
    let digest = match algorithm {
        Algorithm::Blake3 => {
            let mut state = blake3::Hasher::new();
            read_chunks(&mut file, ctx, |bytes| {
                state.update(bytes);
            })?;
            state.finalize().to_hex().to_string()
        }
        Algorithm::Sha256 => digest::<Sha256>(&mut file, ctx)?,
        Algorithm::Md5 => digest::<md5::Md5>(&mut file, ctx)?,
    };
    check_identity(path, &identity, &file.metadata()?)?;
    check_identity(path, &identity, &fs::metadata(path)?)?;
    cache::save(&target, identity, &digest)?;
    ctx.progress();
    Ok(digest)
}

fn check_identity(
    path: &Path,
    identity: &cache::Identity,
    metadata: &Metadata,
) -> Result<(), Error> {
    if !metadata.is_file() || *identity != cache::Identity::from(metadata) {
        return Err(Error::FileChanged(path.into()));
    }
    Ok(())
}

fn digest<D: Digest>(file: &mut File, ctx: &mut dyn Ctx<Response>) -> Result<String, Error> {
    let mut state = D::new();
    read_chunks(file, ctx, |bytes| state.update(bytes))?;
    Ok(state
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn read_chunks(
    file: &mut File,
    ctx: &mut dyn Ctx<Response>,
    mut update: impl FnMut(&[u8]),
) -> Result<(), Error> {
    let mut buffer = [0; 64 * 1024];
    loop {
        check_stop(ctx)?;
        match file.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(count) => {
                update(&buffer[..count]);
                ctx.progress();
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
}
