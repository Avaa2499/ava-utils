//! Message frames: 4-byte length (big-endian), a kind byte, the message number the frame
//! is for (8 bytes, big-endian), then the payload. The length counts everything after
//! itself.

use std::fmt;
use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

/// The build this program was made as: `AU_BUILD_ID` at compile time, else the package version.
pub const BUILD_ID: &str = match option_env!("AU_BUILD_ID") {
    Some(id) => id,
    None => env!("CARGO_PKG_VERSION"),
};

/// The default size limit for one frame's payload: 64 KiB.
pub const DEFAULT_SIZE_LIMIT: usize = 64 * 1024;

/// Kind byte + message number.
const HEADER: usize = 1 + 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Hello,
    Data,
    Received,
    StillWorking,
    Done,
    Goodbye,
}

impl Kind {
    fn byte(self) -> u8 {
        match self {
            Self::Hello => 1,
            Self::Data => 2,
            Self::Received => 3,
            Self::StillWorking => 4,
            Self::Done => 5,
            Self::Goodbye => 6,
        }
    }

    fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            1 => Self::Hello,
            2 => Self::Data,
            3 => Self::Received,
            4 => Self::StillWorking,
            5 => Self::Done,
            6 => Self::Goodbye,
            _ => return None,
        })
    }
}

#[derive(Debug)]
pub enum FrameError {
    Io(io::Error),
    /// The payload (or the declared length) goes over the size limit.
    TooBig {
        size: usize,
        limit: usize,
    },
    /// The declared length is too short to hold a kind and a number.
    TooShort(usize),
    BadKind(u8),
    /// A data payload that says it holds a path (not supported yet) or something unknown.
    BadDataForm(u8),
    /// The other side is a different build.
    BuildMismatch {
        ours: String,
        theirs: String,
    },
    /// The payload is not the JSON the kind needs.
    BadPayload(String),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::TooBig { size, limit } => {
                write!(f, "frame of {size} bytes is over the size limit of {limit}")
            }
            Self::TooShort(len) => write!(f, "frame length {len} is too short"),
            Self::BadKind(byte) => write!(f, "unknown message kind {byte}"),
            Self::BadDataForm(byte) => write!(f, "unsupported data form {byte}"),
            Self::BuildMismatch { ours, theirs } => {
                write!(f, "build id mismatch: ours {ours:?}, theirs {theirs:?}")
            }
            Self::BadPayload(message) => write!(f, "bad payload: {message}"),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<io::Error> for FrameError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: Kind,
    /// The number of the data message this frame is for (0 for hello and goodbye).
    pub number: u64,
    pub payload: Vec<u8>,
}

/// The first byte of a data payload says whether the rest is bytes or a path.
const FORM_BYTES: u8 = 0;
const FORM_PATH: u8 = 1;

impl Frame {
    pub fn new(kind: Kind, number: u64, payload: Vec<u8>) -> Self {
        Self {
            kind,
            number,
            payload,
        }
    }

    /// A data frame holding bytes.
    pub fn data(number: u64, bytes: &[u8]) -> Self {
        let mut payload = Vec::with_capacity(bytes.len() + 1);
        payload.push(FORM_BYTES);
        payload.extend_from_slice(bytes);
        Self::new(Kind::Data, number, payload)
    }

    /// The bytes of a data frame. A path (not supported yet) is an error.
    pub fn data_bytes(&self) -> Result<&[u8], FrameError> {
        match self.payload.split_first() {
            Some((&FORM_BYTES, rest)) => Ok(rest),
            Some((&FORM_PATH, _)) => Err(FrameError::BadDataForm(FORM_PATH)),
            Some((&other, _)) => Err(FrameError::BadDataForm(other)),
            None => Err(FrameError::BadPayload("empty data payload".into())),
        }
    }

    /// A hello frame from `name`, carrying [`BUILD_ID`].
    pub fn hello(name: &str) -> Self {
        Self::hello_with_build(name, BUILD_ID)
    }

    pub fn hello_with_build(name: &str, build: &str) -> Self {
        let hello = Hello {
            name: name.to_string(),
            build: build.to_string(),
        };
        let payload = serde_json::to_vec(&hello).expect("hello serializes");
        Self::new(Kind::Hello, 0, payload)
    }

    /// Check a received hello: it must be a hello with our build id. Returns the sender's name.
    pub fn check_hello(&self) -> Result<String, FrameError> {
        self.check_hello_with_build(BUILD_ID)
    }

    pub fn check_hello_with_build(&self, ours: &str) -> Result<String, FrameError> {
        if self.kind != Kind::Hello {
            return Err(FrameError::BadPayload(format!(
                "expected hello, got {:?}",
                self.kind
            )));
        }
        let hello: Hello = serde_json::from_slice(&self.payload)
            .map_err(|error| FrameError::BadPayload(error.to_string()))?;
        if hello.build != ours {
            return Err(FrameError::BuildMismatch {
                ours: ours.to_string(),
                theirs: hello.build,
            });
        }
        Ok(hello.name)
    }

    /// The frame as bytes, or [`FrameError::TooBig`] if the payload is over `limit`.
    pub fn encode(&self, limit: usize) -> Result<Vec<u8>, FrameError> {
        if self.payload.len() > limit {
            return Err(FrameError::TooBig {
                size: self.payload.len(),
                limit,
            });
        }
        let length =
            u32::try_from(HEADER + self.payload.len()).map_err(|_| FrameError::TooBig {
                size: self.payload.len(),
                limit,
            })?;
        let mut bytes = Vec::with_capacity(4 + HEADER + self.payload.len());
        bytes.extend_from_slice(&length.to_be_bytes());
        bytes.push(self.kind.byte());
        bytes.extend_from_slice(&self.number.to_be_bytes());
        bytes.extend_from_slice(&self.payload);
        Ok(bytes)
    }

    pub fn write_to(&self, writer: &mut impl Write, limit: usize) -> Result<(), FrameError> {
        let bytes = self.encode(limit)?;
        writer.write_all(&bytes)?;
        writer.flush()?;
        Ok(())
    }

    /// Read one frame. A declared length over `limit` is refused before its body is read.
    pub fn read_from(reader: &mut impl Read, limit: usize) -> Result<Self, FrameError> {
        let mut length = [0u8; 4];
        reader.read_exact(&mut length)?;
        let length = u32::from_be_bytes(length) as usize;
        if length < HEADER {
            return Err(FrameError::TooShort(length));
        }
        let size = length - HEADER;
        if size > limit {
            return Err(FrameError::TooBig { size, limit });
        }
        let mut body = vec![0u8; length];
        reader.read_exact(&mut body)?;
        let kind = Kind::from_byte(body[0]).ok_or(FrameError::BadKind(body[0]))?;
        let number = u64::from_be_bytes(body[1..HEADER].try_into().expect("8 bytes"));
        body.drain(..HEADER);
        Ok(Self {
            kind,
            number,
            payload: body,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Hello {
    name: String,
    build: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let frame = Frame::data(42, b"hello");
        let bytes = frame.encode(DEFAULT_SIZE_LIMIT).unwrap();
        assert_eq!(&bytes[..4], &(9u32 + 6).to_be_bytes());
        let back = Frame::read_from(&mut bytes.as_slice(), DEFAULT_SIZE_LIMIT).unwrap();
        assert_eq!(back, frame);
        assert_eq!(back.data_bytes().unwrap(), b"hello");
    }

    #[test]
    fn every_kind_round_trips() {
        for kind in [
            Kind::Hello,
            Kind::Data,
            Kind::Received,
            Kind::StillWorking,
            Kind::Done,
            Kind::Goodbye,
        ] {
            let frame = Frame::new(kind, u64::MAX, vec![1, 2, 3]);
            let bytes = frame.encode(DEFAULT_SIZE_LIMIT).unwrap();
            let back = Frame::read_from(&mut bytes.as_slice(), DEFAULT_SIZE_LIMIT).unwrap();
            assert_eq!(back, frame);
        }
    }

    #[test]
    fn size_limit_rejected_on_encode() {
        let frame = Frame::new(Kind::Done, 1, vec![0; 11]);
        assert!(matches!(
            frame.encode(10),
            Err(FrameError::TooBig {
                size: 11,
                limit: 10
            })
        ));
        assert!(frame.encode(11).is_ok());
    }

    #[test]
    fn size_limit_rejected_on_read_before_body() {
        let bytes = Frame::new(Kind::Done, 1, vec![0; 11]).encode(100).unwrap();
        let mut truncated = &bytes[..4];
        assert!(matches!(
            Frame::read_from(&mut truncated, 10),
            Err(FrameError::TooBig {
                size: 11,
                limit: 10
            })
        ));
    }

    #[test]
    fn huge_declared_length_is_an_error_not_a_panic() {
        let bytes = u32::MAX.to_be_bytes();
        assert!(matches!(
            Frame::read_from(&mut bytes.as_slice(), DEFAULT_SIZE_LIMIT),
            Err(FrameError::TooBig { .. })
        ));
    }

    #[test]
    fn bad_kind_rejected() {
        let mut bytes = Frame::new(Kind::Done, 1, vec![]).encode(10).unwrap();
        bytes[4] = 99;
        assert!(matches!(
            Frame::read_from(&mut bytes.as_slice(), 10),
            Err(FrameError::BadKind(99))
        ));
        bytes[4] = 0;
        assert!(matches!(
            Frame::read_from(&mut bytes.as_slice(), 10),
            Err(FrameError::BadKind(0))
        ));
    }

    #[test]
    fn too_short_rejected() {
        let bytes = 3u32.to_be_bytes();
        assert!(matches!(
            Frame::read_from(&mut bytes.as_slice(), 10),
            Err(FrameError::TooShort(3))
        ));
    }

    #[test]
    fn truncated_body_is_io_error() {
        let bytes = Frame::data(1, b"abc").encode(10).unwrap();
        let cut = &bytes[..bytes.len() - 1];
        assert!(matches!(
            Frame::read_from(&mut &*cut, 10),
            Err(FrameError::Io(_))
        ));
    }

    #[test]
    fn hello_with_same_build_accepted() {
        let hello = Frame::hello("au");
        assert_eq!(hello.check_hello().unwrap(), "au");
    }

    #[test]
    fn hello_with_other_build_refused() {
        let hello = Frame::hello_with_build("au", "other-build");
        assert!(matches!(
            hello.check_hello(),
            Err(FrameError::BuildMismatch { .. })
        ));
        assert!(
            Frame::hello("au")
                .check_hello_with_build("another")
                .is_err()
        );
    }

    #[test]
    fn non_hello_is_not_a_hello() {
        assert!(Frame::data(1, b"x").check_hello().is_err());
    }

    #[test]
    fn path_data_is_refused_for_now() {
        let frame = Frame::new(Kind::Data, 1, vec![FORM_PATH, b'/']);
        assert!(matches!(
            frame.data_bytes(),
            Err(FrameError::BadDataForm(1))
        ));
    }
}
