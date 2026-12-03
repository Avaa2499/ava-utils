//! Looks up, adds and changes contacts.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! Contacts are vCards in one local `.vcf` file whose path the caller gives.
//! Changes rewrite only the card being changed; every other byte of the file is kept.

pub mod vcard;

use std::fmt;
use std::io;
use std::path::PathBuf;

pub use vcard::Problem;

/// One contact as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    /// The card's UID. Cards without one can be found but not changed or deleted.
    pub uid: Option<String>,
    /// From FN, or built from N when FN is missing.
    pub name: String,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
}

/// A new contact to add.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NewContact {
    pub name: String,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
}

/// Changes to one contact. `None` leaves a field as it is; a list replaces all old values.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContactChange {
    pub uid: String,
    pub name: Option<String>,
    pub emails: Option<Vec<String>>,
    pub phones: Option<Vec<String>>,
}

/// What the crate is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Contacts whose name or email contains the text (ignoring case), or whose phone
    /// number contains its digits. Empty finds everyone.
    Find {
        query: String,
    },
    Add(NewContact),
    Change(ContactChange),
    /// Only done when asked for, by UID.
    Delete {
        uid: String,
    },
}

/// What the crate gives back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    /// Contacts sorted by name. `problems` lists entries that could not be read;
    /// they are skipped and left untouched in the file.
    Contacts {
        contacts: Vec<Contact>,
        problems: Vec<Problem>,
    },
    Added(Contact),
    Changed(Contact),
    Deleted {
        uid: String,
    },
}

/// Everything that can go wrong.
#[derive(Debug)]
pub enum Error {
    /// The request itself is not usable (empty name, line break in an email, ...).
    BadInput(String),
    NotFound {
        uid: String,
    },
    Io {
        path: PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadInput(why) => write!(f, "bad input: {why}"),
            Error::NotFound { uid } => write!(f, "no contact with UID {uid:?}"),
            Error::Io { path, source } => write!(f, "{}: {source}", path.display()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}
