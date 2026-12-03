//! Looks up, adds and changes contacts.
//!
//! Contacts are vCards in one local `.vcf` file (setting `file`). The line format comes
//! from the `cards` library; this crate keeps only what names, emails and phones mean.
//! Changes rewrite only the card being changed; every other byte of the file is kept.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use au_core::{Ctx, Level};
use cards::{Component, Logical};

pub use cards::Problem;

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

/// What the crate is asked to do. One variant per command in `manifest.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Every contact.
    List,
    /// Contacts whose name or email contains the text (ignoring case), or whose phone
    /// number contains its digits (at least three). Empty finds everyone.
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
    /// More than one card has this UID, so it is not clear which one to change.
    DuplicateUid {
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
            Error::DuplicateUid { uid } => write!(f, "several contacts have UID {uid:?}"),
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

/// The crate's one door.
pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let path = file_path(ctx);
    match request {
        Request::List => {
            let (contacts, problems) = all_contacts(&path, ctx)?;
            Ok(Response::Contacts { contacts, problems })
        }
        Request::Find { query } => {
            let (contacts, problems) = all_contacts(&path, ctx)?;
            let contacts = contacts
                .into_iter()
                .filter(|c| matches(c, &query))
                .collect();
            Ok(Response::Contacts { contacts, problems })
        }
        Request::Add(new) => add(&path, new, ctx),
        Request::Change(change) => change_contact(&path, change, ctx),
        Request::Delete { uid } => delete(&path, uid, ctx),
    }
}

/// The `file` setting, relative to the data folder unless absolute.
fn file_path(ctx: &dyn Ctx<Response>) -> PathBuf {
    let file = ctx
        .setting("file")
        .filter(|f| !f.trim().is_empty())
        .unwrap_or_else(|| "contacts.vcf".to_string());
    ctx.data_dir().join(file)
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

/// The file as read: its text, logical lines, cards and the entries that could not be read.
struct Parsed {
    text: String,
    lines: Vec<Logical>,
    cards: Vec<Component>,
    problems: Vec<Problem>,
}

fn load(path: &Path, ctx: &mut dyn Ctx<Response>) -> Result<Parsed, Error> {
    let text = read_text(path)?;
    let lines = cards::unfold(&text);
    let (cards, mut problems) = cards::components(&lines, "VCARD");
    problems.extend(outside_cards(&lines));
    problems.sort_by_key(|p| p.line);
    if !problems.is_empty() {
        ctx.log(
            Level::Yellow,
            &format!(
                "{}: {} entries could not be read",
                path.display(),
                problems.len()
            ),
        );
    }
    Ok(Parsed {
        text,
        lines,
        cards,
        problems,
    })
}

/// Lines that are not inside any card. `cards::components` ignores them; contacts reports them.
fn outside_cards(lines: &[Logical]) -> Vec<Problem> {
    let mut inside = false;
    let mut problems = Vec::new();
    for l in lines {
        if l.text.trim().is_empty() {
            continue;
        }
        let parsed = cards::parse_line(&l.text);
        let edge = parsed
            .as_ref()
            .ok()
            .filter(|cl| cl.value.trim().eq_ignore_ascii_case("VCARD"))
            .map(|cl| cl.name.as_str());
        match edge {
            Some("BEGIN") => inside = true,
            Some("END") => inside = false,
            _ if inside => {}
            _ => problems.push(Problem {
                line: l.line_no,
                reason: match parsed {
                    Err(reason) => reason.to_string(),
                    Ok(_) => "line outside any card".to_string(),
                },
            }),
        }
    }
    problems
}

/// Turns one card into a Contact.
fn to_contact(card: &Component) -> Contact {
    let text = |name| card.get(name).map(|l| cards::unescape(l.value.trim()));
    let name = text("FN")
        .filter(|n| !n.trim().is_empty())
        .or_else(|| {
            // N is family;given;additional;prefix;suffix.
            card.get("N").map(|l| {
                let p = cards::split_structured(&l.value);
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
            .map(|l| cards::unescape(l.value.trim()))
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
fn all_contacts(
    path: &Path,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(Vec<Contact>, Vec<Problem>), Error> {
    let parsed = load(path, ctx)?;
    let mut contacts = Vec::with_capacity(parsed.cards.len());
    for card in &parsed.cards {
        contacts.push(to_contact(card));
        ctx.progress();
    }
    contacts.sort_by_key(|c| c.name.to_lowercase());
    Ok((contacts, parsed.problems))
}

fn digits(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).collect()
}

/// Does this contact match the query? Name and emails: contains, ignoring case.
/// Phones: contains the query's digits, if the query has at least three.
fn matches(contact: &Contact, query: &str) -> bool {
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

/// A one-line value: trimmed, not empty, no line breaks.
fn one_line(what: &str, v: &str) -> Result<String, Error> {
    let v = v.trim();
    if v.is_empty() {
        return Err(Error::BadInput(format!("empty {what}")));
    }
    if v.contains(['\n', '\r']) {
        return Err(Error::BadInput(format!("line break in {what} {v:?}")));
    }
    Ok(v.to_string())
}

fn one_lines(what: &str, vs: &[String]) -> Result<Vec<String>, Error> {
    vs.iter().map(|v| one_line(what, v)).collect()
}

/// Folded content lines `NAME:value` for each value.
fn prop_lines(name: &str, values: &[String]) -> String {
    values
        .iter()
        .map(|v| cards::fold(&format!("{name}:{}", cards::escape(v))))
        .collect()
}

fn write(path: &Path, text: &str) -> Result<(), Error> {
    cards::write_atomic(path, text.as_bytes()).map_err(io_err(path))
}

fn add(path: &Path, new: NewContact, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let name = one_line("name", &new.name)?;
    let emails = one_lines("email", &new.emails)?;
    let phones = one_lines("phone", &new.phones)?;
    let mut text = read_text(path)?;
    let uid = cards::new_uid();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push_str("\r\n");
    }
    text.push_str("BEGIN:VCARD\r\nVERSION:4.0\r\n");
    text.push_str(&cards::fold(&format!("UID:{}", cards::escape(&uid))));
    text.push_str(&prop_lines("FN", std::slice::from_ref(&name)));
    text.push_str(&prop_lines("EMAIL", &emails));
    text.push_str(&prop_lines("TEL", &phones));
    text.push_str("END:VCARD\r\n");
    write(path, &text)?;
    ctx.log(Level::Info, &format!("added contact {uid:?} ({name})"));
    Ok(Response::Added(Contact {
        uid: Some(uid),
        name,
        emails,
        phones,
    }))
}

fn card_uid(card: &Component) -> Option<String> {
    card.get("UID").map(|l| cards::unescape(l.value.trim()))
}

/// The one card with this UID.
fn find_card<'a>(
    parsed: &'a Parsed,
    uid: &str,
    ctx: &mut dyn Ctx<Response>,
) -> Result<&'a Component, Error> {
    let mut found = None;
    for card in &parsed.cards {
        ctx.progress();
        if card_uid(card).as_deref() == Some(uid) {
            if found.is_some() {
                return Err(Error::DuplicateUid {
                    uid: uid.to_string(),
                });
            }
            found = Some(card);
        }
    }
    found.ok_or_else(|| Error::NotFound {
        uid: uid.to_string(),
    })
}

/// Byte range of a card in the file, from its BEGIN line to the end of its END line.
fn card_span(parsed: &Parsed, card: &Component) -> (usize, usize) {
    (parsed.lines[card.begin].start, parsed.lines[card.end].end)
}

fn change_contact(
    path: &Path,
    change: ContactChange,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let name = change
        .name
        .as_deref()
        .map(|n| one_line("name", n))
        .transpose()?;
    let emails = change
        .emails
        .as_deref()
        .map(|e| one_lines("email", e))
        .transpose()?;
    let phones = change
        .phones
        .as_deref()
        .map(|p| one_lines("phone", p))
        .transpose()?;
    let parsed = load(path, ctx)?;
    let card = find_card(&parsed, &change.uid, ctx)?;

    // Properties being replaced, each with its new lines. The new lines go where the
    // first old one was, or before END:VCARD if there was none.
    let mut groups: Vec<(&str, String, bool)> = Vec::new();
    if let Some(n) = &name {
        groups.push(("FN", prop_lines("FN", std::slice::from_ref(n)), false));
    }
    if let Some(e) = &emails {
        groups.push(("EMAIL", prop_lines("EMAIL", e), false));
    }
    if let Some(p) = &phones {
        groups.push(("TEL", prop_lines("TEL", p), false));
    }
    let mut new_card = String::new();
    for i in card.begin..=card.end {
        if i == card.end {
            for (_, lines, done) in groups.iter_mut().filter(|g| !g.2) {
                new_card.push_str(lines);
                *done = true;
            }
        }
        let replaced = card
            .props
            .iter()
            .find(|(at, _)| *at == i)
            .and_then(|(_, p)| groups.iter_mut().find(|g| g.0 == p.name));
        match replaced {
            Some((_, lines, done)) => {
                if !*done {
                    new_card.push_str(lines);
                    *done = true;
                }
            }
            None => {
                let l = &parsed.lines[i];
                new_card.push_str(&parsed.text[l.start..l.end]);
            }
        }
    }

    let (start, end) = card_span(&parsed, card);
    let mut text = String::with_capacity(parsed.text.len() + new_card.len());
    text.push_str(&parsed.text[..start]);
    text.push_str(&new_card);
    text.push_str(&parsed.text[end..]);
    write(path, &text)?;
    ctx.log(Level::Info, &format!("changed contact {:?}", change.uid));

    let (mut changed, _) = cards::components(&cards::unfold(&new_card), "VCARD");
    let contact = changed.pop().map(|c| to_contact(&c)).ok_or_else(|| {
        Error::BadInput(format!("contact {:?} could not be read back", change.uid))
    })?;
    Ok(Response::Changed(contact))
}

fn delete(path: &Path, uid: String, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let parsed = load(path, ctx)?;
    let card = find_card(&parsed, &uid, ctx)?;
    let (start, end) = card_span(&parsed, card);
    let mut text = String::with_capacity(parsed.text.len());
    text.push_str(&parsed.text[..start]);
    text.push_str(&parsed.text[end..]);
    write(path, &text)?;
    ctx.log(Level::Info, &format!("deleted contact {uid:?}"));
    Ok(Response::Deleted { uid })
}

#[cfg(test)]
mod tests;
