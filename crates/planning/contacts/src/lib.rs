//! Looks up, adds and changes contacts.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! Contacts are vCards in one local `.vcf` file whose path the caller gives.
//! Changes rewrite only the card being changed; every other byte of the file is kept.

pub mod vcard;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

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

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Reads the contacts file. A missing file has no contacts.
fn read_text(path: &Path) -> Result<String, Error> {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| Error::Io {
            path: path.to_path_buf(),
            source: io::Error::new(io::ErrorKind::InvalidData, "file is not UTF-8"),
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(io_err(path)(e)),
    }
}

/// Turns one card into a Contact.
fn to_contact(card: &vcard::Card) -> Contact {
    let text = |name| card.get(name).map(|l| vcard::unescape(l.value.trim()));
    let name = text("FN")
        .filter(|n| !n.trim().is_empty())
        .or_else(|| {
            // N is family;given;additional;prefix;suffix.
            card.get("N").map(|l| {
                let p = vcard::split_structured(&l.value);
                let order = [3, 1, 2, 0, 4];
                order
                    .iter()
                    .filter_map(|&i| p.get(i))
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
        })
        .unwrap_or_default();
    let list = |name| {
        card.all(name)
            .map(|l| vcard::unescape(l.value.trim()))
            .filter(|v| !v.is_empty())
            .collect()
    };
    Contact {
        uid: text("UID"),
        name,
        emails: list("EMAIL"),
        phones: list("TEL"),
    }
}

/// Every contact in the file, sorted by name, plus the entries that could not be read.
pub fn all_contacts(path: &Path) -> Result<(Vec<Contact>, Vec<Problem>), Error> {
    let text = read_text(path)?;
    let lines = vcard::unfold(&text);
    let (cards, problems) = vcard::cards(&lines);
    let mut contacts: Vec<Contact> = cards.iter().map(to_contact).collect();
    contacts.sort_by_key(|c| c.name.to_lowercase());
    Ok((contacts, problems))
}

fn digits(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).collect()
}

/// Does this contact match the query? Name and emails: contains, ignoring case.
/// Phones: contains the query's digits, if the query has at least three.
pub fn matches(contact: &Contact, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    if contact.name.to_lowercase().contains(&q)
        || contact.emails.iter().any(|e| e.to_lowercase().contains(&q))
    {
        return true;
    }
    let qd = digits(&q);
    qd.len() >= 3 && contact.phones.iter().any(|p| digits(p).contains(&qd))
}

/// Finds a person by name, email or phone number.
pub fn find(path: &Path, query: &str) -> Result<(Vec<Contact>, Vec<Problem>), Error> {
    let (contacts, problems) = all_contacts(path)?;
    let found = contacts.into_iter().filter(|c| matches(c, query)).collect();
    Ok((found, problems))
}

#[cfg(test)]
mod tests;
