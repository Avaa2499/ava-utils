//! BEGIN/END components (VEVENT, VTODO, VCARD, ...).

use crate::line::{ContentLine, Logical, parse_line};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Something in the file that could not be understood. The rest is still used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// One component found in the file.
#[derive(Debug, Clone)]
pub struct Component {
    /// Index of the BEGIN line and END line in the logical lines.
    pub begin: usize,
    pub end: usize,
    /// Its own properties (not those of nested components), with their logical line index.
    pub props: Vec<(usize, ContentLine)>,
}

impl Component {
    /// The first property called `name` (upper-case).
    pub fn get(&self, name: &str) -> Option<&ContentLine> {
        self.props.iter().map(|(_, p)| p).find(|p| p.name == name)
    }

    /// Every property called `name` (upper-case), in file order.
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a ContentLine> + 'a {
        self.props
            .iter()
            .map(|(_, p)| p)
            .filter(move |p| p.name == name)
    }
}

/// Finds every `kind` component (e.g. `VEVENT`, `VCARD`), case-insensitively. Components of
/// other kinds nested inside are skipped over. Broken ones are reported and skipped; the
/// others are kept. Lines outside any `kind` component are ignored.
pub fn components(lines: &[Logical], kind: &str) -> (Vec<Component>, Vec<Problem>) {
    struct Open {
        begin: usize,
        depth: usize,
        props: Vec<(usize, ContentLine)>,
    }
    let mut found = Vec::new();
    let mut problems = Vec::new();
    let mut cur: Option<Open> = None;
    for (i, l) in lines.iter().enumerate() {
        if l.text.trim().is_empty() {
            continue;
        }
        let cl = match parse_line(&l.text) {
            Ok(cl) => cl,
            Err(reason) => {
                if cur.is_some() {
                    problems.push(Problem {
                        line: l.line_no,
                        reason: reason.to_string(),
                    });
                }
                continue;
            }
        };
        let is_kind = cl.value.trim().eq_ignore_ascii_case(kind);
        match cl.name.as_str() {
            "BEGIN" if is_kind => {
                if let Some(open) = cur.take() {
                    problems.push(Problem {
                        line: lines[open.begin].line_no,
                        reason: format!("BEGIN:{kind} without END:{kind}"),
                    });
                }
                cur = Some(Open {
                    begin: i,
                    depth: 0,
                    props: Vec::new(),
                });
            }
            "BEGIN" => {
                if let Some(open) = cur.as_mut() {
                    open.depth += 1;
                }
            }
            "END" => match cur.take() {
                Some(mut open) if open.depth > 0 => {
                    open.depth -= 1;
                    cur = Some(open);
                }
                Some(open) if is_kind => found.push(Component {
                    begin: open.begin,
                    end: i,
                    props: open.props,
                }),
                Some(open) => problems.push(Problem {
                    line: lines[open.begin].line_no,
                    reason: format!("{kind} closed by END:{}", cl.value.trim()),
                }),
                None if is_kind => problems.push(Problem {
                    line: l.line_no,
                    reason: format!("END:{kind} without BEGIN:{kind}"),
                }),
                None => {}
            },
            _ => {
                if let Some(open) = cur.as_mut()
                    && open.depth == 0
                {
                    open.props.push((i, cl));
                }
            }
        }
    }
    if let Some(open) = cur {
        problems.push(Problem {
            line: lines[open.begin].line_no,
            reason: format!("BEGIN:{kind} without END:{kind}"),
        });
    }
    (found, problems)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::unfold;

    #[test]
    fn components_skip_broken_and_nested() {
        let src = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:a\nBEGIN:VALARM\nSUMMARY:x\nEND:VALARM\nEND:VEVENT\nBEGIN:VEVENT\nSUMMARY:broken\nBEGIN:VEVENT\nSUMMARY:b\nEND:VEVENT\nEND:VCALENDAR\n";
        let lines = unfold(src);
        let (c, p) = components(&lines, "VEVENT");
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].props.len(), 1);
        assert_eq!((c[0].begin, c[0].end), (1, 6));
        assert_eq!(c[0].get("SUMMARY").unwrap().value, "a");
        assert_eq!(c[1].get("SUMMARY").unwrap().value, "b");
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].line, 8);
        assert_eq!(p[0].to_string(), "line 8: BEGIN:VEVENT without END:VEVENT");
    }

    #[test]
    fn cards_with_crlf_folding_and_stray_lines() {
        let src = "BEGIN:VCARD\r\nFN:A\r\nEMAIL:a@x\r\nEMAIL:b@x\r\nNOTE:long\r\n  note\r\nEND:VCARD\r\nstray\r\nbegin:vcard\r\nFN:B\r\nend:vcard\r\n";
        let lines = unfold(src);
        let (c, p) = components(&lines, "VCARD");
        assert!(p.is_empty());
        assert_eq!(c.len(), 2);
        let emails: Vec<&str> = c[0].all("EMAIL").map(|l| l.value.as_str()).collect();
        assert_eq!(emails, ["a@x", "b@x"]);
        assert_eq!(c[0].get("NOTE").unwrap().value, "long note");
        assert_eq!(c[1].get("FN").unwrap().value, "B");
        assert!(c[1].get("NOTE").is_none());
    }

    #[test]
    fn components_report_mismatches() {
        let src = "END:VTODO\nBEGIN:VTODO\nbad line\nEND:VEVENT\nBEGIN:VTODO\nSUMMARY:\n";
        let lines = unfold(src);
        let (c, p) = components(&lines, "VTODO");
        assert!(c.is_empty());
        let got: Vec<(usize, &str)> = p.iter().map(|p| (p.line, p.reason.as_str())).collect();
        assert_eq!(
            got,
            [
                (1, "END:VTODO without BEGIN:VTODO"),
                (3, "expected ':' after property name"),
                (2, "VTODO closed by END:VEVENT"),
                (5, "BEGIN:VTODO without END:VTODO"),
            ]
        );
    }

    #[test]
    fn components_of_empty_input() {
        let (c, p) = components(&[], "VEVENT");
        assert!(c.is_empty() && p.is_empty());
        let (c, p) = components(&unfold("BEGIN:VEVENT\n\nEND:VEVENT\n"), "VEVENT");
        assert_eq!(c.len(), 1);
        assert!(c[0].props.is_empty() && p.is_empty());
    }
}
