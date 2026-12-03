//! Minimal vCard (RFC 6350 / 2426) text handling: just enough to read and edit cards
//! without touching any other byte of the file.
//!
//! The line syntax is the same as iCalendar's; this is adapted from calendar's ical.rs
//! (minus dates). If both grow, move the shared part into a library crate.

use std::fmt;

/// One logical line (after unfolding), and where its physical lines sit in the source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logical {
    pub text: String,
    /// Byte range in the source, including the line ending(s).
    pub start: usize,
    pub end: usize,
    /// 1-based physical line number where it starts.
    pub line_no: usize,
}

/// Splits source text into logical lines. Continuation lines start with a space or tab.
pub fn unfold(src: &str) -> Vec<Logical> {
    let mut out: Vec<Logical> = Vec::new();
    let mut pos = 0;
    for (i, phys) in src.split_inclusive('\n').enumerate() {
        let start = pos;
        pos += phys.len();
        let content = phys
            .strip_suffix('\n')
            .map(|s| s.strip_suffix('\r').unwrap_or(s))
            .unwrap_or(phys);
        if let (Some(last), true) = (out.last_mut(), content.starts_with([' ', '\t'])) {
            last.text.push_str(&content[1..]);
            last.end = pos;
            continue;
        }
        out.push(Logical {
            text: content.to_string(),
            start,
            end: pos,
            line_no: i + 1,
        });
    }
    out
}

/// A parsed content line: `[group.]NAME;PARAM=VALUE:value`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentLine {
    /// Upper-cased, without any `group.` prefix.
    pub name: String,
    /// Names upper-cased, values with surrounding quotes removed. A vCard 2.1 bare
    /// parameter (`TEL;HOME:`) is read as `TYPE=HOME`.
    pub params: Vec<(String, String)>,
    /// Raw value, still escaped.
    pub value: String,
}

pub fn parse_line(text: &str) -> Result<ContentLine, &'static str> {
    let is_name_char = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let name_end = text
        .find(|c: char| !is_name_char(c) && c != '.')
        .unwrap_or(text.len());
    let full = &text[..name_end];
    let name = full.rsplit('.').next().unwrap_or_default();
    if name.is_empty() {
        return Err("line has no property name");
    }
    let name = name.to_ascii_uppercase();
    let mut rest = &text[name_end..];
    let mut params = Vec::new();
    loop {
        if let Some(r) = rest.strip_prefix(':') {
            return Ok(ContentLine {
                name,
                params,
                value: r.to_string(),
            });
        }
        let Some(r) = rest.strip_prefix(';') else {
            return Err("expected ':' after property name");
        };
        let pn_end = r.find(|c: char| !is_name_char(c)).unwrap_or(r.len());
        if pn_end == 0 {
            return Err("empty parameter name");
        }
        let pname = r[..pn_end].to_ascii_uppercase();
        let Some(r) = r[pn_end..].strip_prefix('=') else {
            params.push(("TYPE".to_string(), pname));
            rest = &r[pn_end..];
            continue;
        };
        let mut value = String::new();
        let mut r = r;
        loop {
            if let Some(q) = r.strip_prefix('"') {
                let Some(close) = q.find('"') else {
                    return Err("unclosed quote in parameter");
                };
                value.push_str(&q[..close]);
                r = &q[close + 1..];
            } else {
                let end = r.find([';', ':', ',']).unwrap_or(r.len());
                value.push_str(&r[..end]);
                r = &r[end..];
            }
            if let Some(next) = r.strip_prefix(',') {
                value.push(',');
                r = next;
            } else {
                break;
            }
        }
        params.push((pname, value));
        rest = r;
    }
}

/// Undoes TEXT escaping (`\\`, `\;`, `\,`, `\n`).
pub fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Splits a structured value (like N) on unescaped `;`, then unescapes each part.
pub fn split_structured(v: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                cur.push('\\');
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            ';' => parts.push(unescape(&std::mem::take(&mut cur))),
            c => cur.push(c),
        }
    }
    parts.push(unescape(&cur));
    parts
}

/// TEXT escaping for property values.
pub fn escape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

/// Folds one logical line to at most 75 bytes per physical line and ends it with CRLF.
pub fn fold(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 8);
    let mut width = 0;
    let mut limit = 75;
    for c in line.chars() {
        if width + c.len_utf8() > limit {
            out.push_str("\r\n ");
            width = 0;
            limit = 74;
        }
        out.push(c);
        width += c.len_utf8();
    }
    out.push_str("\r\n");
    out
}

/// Something in the file that could not be understood. The rest is still used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// 1-based line number in the file.
    pub line: usize,
    pub reason: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.reason)
    }
}

/// One card found in the file.
#[derive(Debug, Clone)]
pub struct Card {
    /// Index of the BEGIN line and END line in the logical lines.
    pub begin: usize,
    pub end: usize,
    /// Its properties, with their logical line index.
    pub props: Vec<(usize, ContentLine)>,
}

impl Card {
    pub fn get(&self, name: &str) -> Option<&ContentLine> {
        self.props.iter().map(|(_, p)| p).find(|p| p.name == name)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a ContentLine> + 'a {
        self.props
            .iter()
            .map(|(_, p)| p)
            .filter(move |p| p.name == name)
    }
}

/// Finds every card. Broken ones are reported and skipped; the others are kept.
pub fn cards(lines: &[Logical]) -> (Vec<Card>, Vec<Problem>) {
    let mut found = Vec::new();
    let mut problems = Vec::new();
    let mut cur: Option<(usize, Vec<(usize, ContentLine)>)> = None;
    let unclosed = |begin: usize| Problem {
        line: lines[begin].line_no,
        reason: "BEGIN:VCARD without END:VCARD".into(),
    };
    for (i, l) in lines.iter().enumerate() {
        if l.text.trim().is_empty() {
            continue;
        }
        let cl = match parse_line(&l.text) {
            Ok(cl) => cl,
            Err(reason) => {
                problems.push(Problem {
                    line: l.line_no,
                    reason: reason.to_string(),
                });
                continue;
            }
        };
        let is_card = cl.value.trim().eq_ignore_ascii_case("VCARD");
        match (cl.name.as_str(), is_card) {
            ("BEGIN", true) => {
                if let Some((begin, _)) = cur.take() {
                    problems.push(unclosed(begin));
                }
                cur = Some((i, Vec::new()));
            }
            ("END", true) => match cur.take() {
                Some((begin, props)) => found.push(Card {
                    begin,
                    end: i,
                    props,
                }),
                None => problems.push(Problem {
                    line: l.line_no,
                    reason: "END:VCARD without BEGIN:VCARD".into(),
                }),
            },
            _ => match cur.as_mut() {
                Some((_, props)) => props.push((i, cl)),
                None => problems.push(Problem {
                    line: l.line_no,
                    reason: "line outside any card".into(),
                }),
            },
        }
    }
    if let Some((begin, _)) = cur {
        problems.push(unclosed(begin));
    }
    (found, problems)
}

/// A fresh unique id for a new card.
pub fn new_uid() -> String {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    // RandomState is seeded randomly, which keeps ids apart across runs and machines.
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(nanos);
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    format!("{nanos:x}-{:016x}@ava-utils", h.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_groups_and_bare_params() {
        let cl = parse_line("item1.EMAIL;type=INTERNET:a@b.c").unwrap();
        assert_eq!(cl.name, "EMAIL");
        assert_eq!(cl.params, [("TYPE".to_string(), "INTERNET".to_string())]);
        let cl = parse_line("TEL;HOME;VOICE:123").unwrap();
        assert_eq!(cl.params.len(), 2);
        assert_eq!(cl.value, "123");
        assert!(parse_line("garbage").is_err());
    }

    #[test]
    fn structured_split() {
        assert_eq!(
            split_structured("Doe\\;Jr;John;;;"),
            ["Doe;Jr", "John", "", "", ""]
        );
    }

    #[test]
    fn fold_and_escape_round_trip() {
        let v = format!("NOTE:{}", escape(&"a,b;c\\d\n".repeat(20)));
        let folded = fold(&v);
        assert!(folded.split("\r\n").all(|l| l.len() <= 75));
        let back = &unfold(&folded)[0].text;
        assert_eq!(back, &v);
        assert_eq!(
            unescape(back.strip_prefix("NOTE:").unwrap()),
            "a,b;c\\d\n".repeat(20)
        );
    }

    #[test]
    fn cards_skip_broken() {
        let src = "BEGIN:VCARD\nFN:A\nEND:VCARD\nstray\nBEGIN:VCARD\nFN:broken\nBEGIN:VCARD\nFN:B\nEND:VCARD\n";
        let lines = unfold(src);
        let (c, p) = cards(&lines);
        assert_eq!(c.len(), 2);
        assert_eq!(c[1].get("FN").unwrap().value, "B");
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].line, p[1].line), (4, 5));
    }

    #[test]
    fn uids_differ() {
        assert_ne!(new_uid(), new_uid());
    }
}
