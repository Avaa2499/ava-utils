use super::*;
use cards::{Component, Logical, components, escape, fold, unescape, unfold};
use std::ops::Range;

pub(super) struct Book {
    lines: Vec<Logical>,
    entries: Vec<(Component, Contact)>,
    pub problems: Vec<String>,
}

pub(super) fn contact(card: &Component) -> Option<Contact> {
    let text = |name| card.get(name).map(|p| unescape(&p.value));
    let list = |name| card.all(name).map(|p| unescape(&p.value)).collect();
    let name = text("FN").filter(|name| !name.trim().is_empty())?;
    Some(Contact {
        uid: text("UID").filter(|uid| !uid.is_empty()),
        name,
        emails: list("EMAIL"),
        phones: list("TEL"),
    })
}

impl Book {
    pub fn read(source: &str, ctx: &mut dyn Ctx<Response>) -> Result<Self, Error> {
        let lines = unfold(source);
        let (cards, problems) = components(&lines, "VCARD");
        let mut problems: Vec<_> = problems.into_iter().map(|p| p.to_string()).collect();
        let mut entries = Vec::new();
        for card in cards {
            check_stop(ctx)?;
            ctx.progress();
            if let Some(contact) = contact(&card) {
                entries.push((card, contact));
            } else {
                problems.push(format!(
                    "line {}: card has no formatted name",
                    lines[card.begin].line_no
                ));
            }
        }
        for problem in &problems {
            check_stop(ctx)?;
            ctx.progress();
            ctx.log(Level::Yellow, problem);
        }
        Ok(Self {
            lines,
            entries,
            problems,
        })
    }

    pub fn find(self, query: &str) -> Response {
        let query = query.to_lowercase();
        let phone_query = digits(&query);
        let match_phone = phone_query.len() >= 3;
        let mut found: Vec<_> = self
            .entries
            .into_iter()
            .map(|(_, contact)| contact)
            .filter(|contact| {
                contact.name.to_lowercase().contains(&query)
                    || contact
                        .emails
                        .iter()
                        .any(|email| email.to_lowercase().contains(&query))
                    || (match_phone
                        && contact
                            .phones
                            .iter()
                            .any(|phone| digits(phone).contains(&phone_query)))
            })
            .collect();
        found.sort_by_cached_key(|contact| (contact.name.to_lowercase(), contact.name.clone()));
        Response {
            outcome: Outcome::Found(found),
            problems: self.problems,
        }
    }

    pub fn by_uid(&self, uid: &str) -> Result<&(Component, Contact), Error> {
        let mut matches = self
            .entries
            .iter()
            .filter(|(_, contact)| contact.uid.as_deref() == Some(uid));
        let found = matches.next().ok_or_else(|| Error::NotFound(uid.into()))?;
        if matches.next().is_some() {
            return Err(Error::AmbiguousUid(uid.into()));
        }
        Ok(found)
    }

    pub fn range(&self, (card, _): &(Component, Contact)) -> Range<usize> {
        self.lines[card.begin].start..self.lines[card.end].end
    }

    pub fn change(
        &self,
        source: &str,
        uid: &str,
        name: Option<String>,
        emails: Option<Vec<String>>,
        phones: Option<Vec<String>>,
    ) -> Result<(Contact, String, Range<usize>), Error> {
        let entry = self.by_uid(uid)?;
        let (card, old) = entry;
        let replacements = [
            ("FN", name.map(|name| vec![name])),
            ("EMAIL", emails),
            ("TEL", phones),
        ];
        let mut updated = String::new();
        let mut cursor = self.lines[card.begin].start;
        for (index, prop) in &card.props {
            if replacements
                .iter()
                .any(|(key, values)| prop.name == *key && values.is_some())
            {
                let line = &self.lines[*index];
                updated.push_str(&source[cursor..line.start]);
                cursor = line.end;
            }
        }
        updated.push_str(&source[cursor..self.lines[card.end].start]);
        for (key, values) in &replacements {
            if let Some(values) = values {
                properties(&mut updated, key, values);
            }
        }
        let end = &self.lines[card.end];
        updated.push_str(&source[end.start..end.end]);
        let [(_, name), (_, emails), (_, phones)] = replacements;
        let contact = Contact {
            uid: old.uid.clone(),
            name: name
                .and_then(|values| values.into_iter().next())
                .unwrap_or_else(|| old.name.clone()),
            emails: emails.unwrap_or_else(|| old.emails.clone()),
            phones: phones.unwrap_or_else(|| old.phones.clone()),
        };
        validate(&contact)?;
        Ok((contact, updated, self.range(entry)))
    }
}

fn digits(value: &str) -> String {
    value.chars().filter(char::is_ascii_digit).collect()
}

pub(super) fn validate(contact: &Contact) -> Result<(), Error> {
    let invalid = |value: &str| value.trim().is_empty() || value.contains(['\0', '\r']);
    if invalid(&contact.name)
        || contact
            .emails
            .iter()
            .chain(&contact.phones)
            .any(|v| invalid(v))
    {
        return Err(Error::InvalidContact);
    }
    Ok(())
}

fn properties(output: &mut String, name: &str, values: &[String]) {
    for value in values {
        output.push_str(&fold(&format!("{name}:{}", escape(value))));
    }
}

pub(super) fn encode(contact: &Contact) -> String {
    let mut card = String::from("BEGIN:VCARD\r\nVERSION:4.0\r\n");
    if let Some(uid) = &contact.uid {
        properties(&mut card, "UID", std::slice::from_ref(uid));
    }
    properties(&mut card, "FN", std::slice::from_ref(&contact.name));
    properties(&mut card, "EMAIL", &contact.emails);
    properties(&mut card, "TEL", &contact.phones);
    card.push_str("END:VCARD\r\n");
    card
}
