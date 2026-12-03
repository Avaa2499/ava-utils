//! TEMPORARY message format. The real format is not decided yet; this is the
//! smallest thing that works so the rest of the prototype can be tried out.
//!
//! One frame on the socket:
//!
//! ```text
//! u32 big-endian  length of everything after this field (kind + id + body)
//! u8              kind (see `Kind`)
//! u64 big-endian  id (message id; for hellos: the sender's instance id)
//! [u8]            body (data bytes; for hellos: the sender's crate name)
//! ```

use std::io::{self, Read, Write};

/// Largest frame body accepted (TEMPORARY limit).
pub const MAX_BODY: usize = 64 * 1024 * 1024;

const HEADER: usize = 1 + 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// User -> used crate, first frame on a new connection: "I use you".
    /// Body: the user's crate name.
    HelloUse = 1,
    /// Reply to `HelloUse` (from the used crate) and to `HelloExist` once the
    /// user has acted on it. Id: instance id. Body: name.
    Welcome = 2,
    /// Used crate -> user, on its own short connection: "I exist, connect to
    /// me". Id: instance id. Body: name.
    HelloExist = 3,
    /// Sender -> receiver: one output message. Id: message id.
    Data = 4,
    /// Receiver -> sender: got message `id`.
    Received = 5,
    /// Receiver -> sender: still working on message `id`.
    StillWorking = 6,
    /// Receiver -> sender: finished message `id`; the sender may drop it.
    Done = 7,
}

impl Kind {
    fn from_u8(b: u8) -> Option<Kind> {
        Some(match b {
            1 => Kind::HelloUse,
            2 => Kind::Welcome,
            3 => Kind::HelloExist,
            4 => Kind::Data,
            5 => Kind::Received,
            6 => Kind::StillWorking,
            7 => Kind::Done,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: Kind,
    pub id: u64,
    pub body: Vec<u8>,
}

impl Frame {
    pub fn new(kind: Kind, id: u64, body: impl Into<Vec<u8>>) -> Frame {
        Frame {
            kind,
            id,
            body: body.into(),
        }
    }

    /// The whole frame as bytes, so it can go out in one `write_all`.
    pub fn encode(&self) -> Vec<u8> {
        let len = (HEADER + self.body.len()) as u32;
        let mut out = Vec::with_capacity(4 + len as usize);
        out.extend_from_slice(&len.to_be_bytes());
        out.push(self.kind as u8);
        out.extend_from_slice(&self.id.to_be_bytes());
        out.extend_from_slice(&self.body);
        out
    }

    pub fn write_to(&self, w: &mut impl Write) -> io::Result<()> {
        w.write_all(&self.encode())?;
        w.flush()
    }

    /// Reads one frame. `Ok(None)` means the other side closed the socket
    /// cleanly between frames (a read returned 0 bytes).
    pub fn read_from(r: &mut impl Read) -> io::Result<Option<Frame>> {
        let mut len = [0u8; 4];
        let mut got = 0;
        while got < 4 {
            match r.read(&mut len[got..]) {
                Ok(0) if got == 0 => return Ok(None),
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => got += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        let len = u32::from_be_bytes(len) as usize;
        if !(HEADER..=HEADER + MAX_BODY).contains(&len) {
            return Err(bad("frame length out of range"));
        }
        let mut buf = vec![0u8; len];
        r.read_exact(&mut buf)?;
        let kind = Kind::from_u8(buf[0]).ok_or_else(|| bad("unknown frame kind"))?;
        let id = u64::from_be_bytes(buf[1..9].try_into().unwrap());
        Ok(Some(Frame {
            kind,
            id,
            body: buf.split_off(HEADER),
        }))
    }
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_every_kind() {
        let kinds = [
            Kind::HelloUse,
            Kind::Welcome,
            Kind::HelloExist,
            Kind::Data,
            Kind::Received,
            Kind::StillWorking,
            Kind::Done,
        ];
        let mut bytes = Vec::new();
        for (i, k) in kinds.iter().enumerate() {
            Frame::new(*k, i as u64 * 1000, vec![i as u8; i])
                .write_to(&mut bytes)
                .unwrap();
        }
        let mut r = &bytes[..];
        for (i, k) in kinds.iter().enumerate() {
            let f = Frame::read_from(&mut r).unwrap().unwrap();
            assert_eq!(f, Frame::new(*k, i as u64 * 1000, vec![i as u8; i]));
        }
        assert_eq!(Frame::read_from(&mut r).unwrap(), None);
    }

    #[test]
    fn truncated_frame_is_an_error() {
        let bytes = Frame::new(Kind::Data, 1, b"hello".to_vec()).encode();
        let mut r = &bytes[..bytes.len() - 1];
        assert!(Frame::read_from(&mut r).is_err());
        let mut r = &bytes[..2];
        assert!(Frame::read_from(&mut r).is_err());
    }

    #[test]
    fn unknown_kind_and_bad_length_are_errors() {
        let mut bytes = Frame::new(Kind::Data, 1, Vec::new()).encode();
        bytes[4] = 99;
        assert!(Frame::read_from(&mut &bytes[..]).is_err());
        let bytes = 3u32.to_be_bytes();
        assert!(Frame::read_from(&mut &bytes[..]).is_err());
    }
}
