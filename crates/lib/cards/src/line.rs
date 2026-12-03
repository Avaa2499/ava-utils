//! Physical and logical lines (RFC 5545 3.1, RFC 6350 3.2) and content lines.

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

/// Splits source text into logical lines. Lines may end in CRLF or LF. A line that starts
/// with a space or tab continues the one before it; that one character is removed.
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

/// Folds one logical line to at most 75 octets per physical line (not counting CRLF,
/// counting the leading space of continuations) and ends it with CRLF. Never splits a
/// UTF-8 character.
pub fn fold(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + line.len() / 74 * 3 + 2);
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

/// A parsed content line: `[group.]NAME;PARAM=VALUE:value`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentLine {
    /// vCard group (`item1` in `item1.EMAIL`), as written. iCalendar has none.
    pub group: Option<String>,
    /// Upper-cased, without the group.
    pub name: String,
    /// Names upper-cased. Values with surrounding quotes removed and RFC 6868 `^`
    /// escapes decoded; a list value keeps its commas. A vCard 2.1 bare parameter
    /// (`TEL;HOME:`) is read as `TYPE=HOME`.
    pub params: Vec<(String, String)>,
    /// Raw value, still escaped.
    pub value: String,
}

impl ContentLine {
    /// The first parameter called `name` (upper-case).
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Parses one logical line.
pub fn parse_line(text: &str) -> Result<ContentLine, &'static str> {
    let is_name_char = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let token_end = |s: &str| s.find(|c: char| !is_name_char(c)).unwrap_or(s.len());
    let mut name_end = token_end(text);
    let mut group = None;
    let mut name_start = 0;
    if text[name_end..].starts_with('.') {
        if name_end == 0 {
            return Err("empty group name");
        }
        group = Some(text[..name_end].to_string());
        name_start = name_end + 1;
        name_end = name_start + token_end(&text[name_start..]);
    }
    if name_end == name_start {
        return Err("line has no property name");
    }
    let name = text[name_start..name_end].to_ascii_uppercase();
    let mut rest = &text[name_end..];
    let mut params = Vec::new();
    loop {
        if let Some(r) = rest.strip_prefix(':') {
            return Ok(ContentLine {
                group,
                name,
                params,
                value: r.to_string(),
            });
        }
        let Some(r) = rest.strip_prefix(';') else {
            return Err("expected ':' after property name");
        };
        let pn_end = token_end(r);
        if pn_end == 0 {
            return Err("empty parameter name");
        }
        let pname = r[..pn_end].to_ascii_uppercase();
        let Some(r) = r[pn_end..].strip_prefix('=') else {
            params.push(("TYPE".to_string(), pname));
            rest = &r[pn_end..];
            continue;
        };
        // Value: a list of plain or quoted parts separated by commas.
        let mut value = String::new();
        let mut r = r;
        loop {
            if let Some(q) = r.strip_prefix('"') {
                let Some(close) = q.find('"') else {
                    return Err("unclosed quote in parameter");
                };
                decode_caret(&q[..close], &mut value);
                r = &q[close + 1..];
            } else {
                let end = r.find([';', ':', ',', '"']).unwrap_or(r.len());
                decode_caret(&r[..end], &mut value);
                r = &r[end..];
                if r.starts_with('"') {
                    return Err("quote inside parameter value");
                }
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

/// RFC 6868: `^n` is a newline, `^^` a caret, `^'` a double quote. Any other `^` is kept.
fn decode_caret(s: &str, out: &mut String) {
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '^' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('n' | 'N') => out.push('\n'),
            Some('^') => out.push('^'),
            Some('\'') => out.push('"'),
            _ => {
                out.push('^');
                continue;
            }
        }
        chars.next();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfold_joins_continuations_and_keeps_offsets() {
        let src = "A:1\r\nB:long\r\n  part\r\nC:3";
        let l = unfold(src);
        assert_eq!(l.len(), 3);
        assert_eq!(l[1].text, "B:long part");
        assert_eq!(&src[l[1].start..l[1].end], "B:long\r\n  part\r\n");
        assert_eq!(l[2].line_no, 4);
        assert_eq!(&src[l[2].start..l[2].end], "C:3");
    }

    #[test]
    fn unfold_crlf_and_lf_alike() {
        let crlf = unfold("A:x\r\n y\r\n\tz\r\nB:\r\n");
        let lf = unfold("A:x\n y\n\tz\nB:\n");
        let texts = |l: &[Logical]| l.iter().map(|l| l.text.clone()).collect::<Vec<_>>();
        assert_eq!(texts(&crlf), ["A:xyz", "B:"]);
        assert_eq!(texts(&lf), texts(&crlf));
        assert_eq!(crlf[1].line_no, 4);
        assert_eq!(lf[1].line_no, 4);
    }

    #[test]
    fn unfold_edge_cases() {
        assert!(unfold("").is_empty());
        let l = unfold(" lead\r\n\r\nA:1\r\n");
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].text, " lead");
        assert_eq!(l[1].text, "");
        // A bare CR inside a line is content, not a line break.
        assert_eq!(unfold("A:a\rb\n")[0].text, "A:a\rb");
    }

    #[test]
    fn fold_short_and_empty() {
        assert_eq!(fold(""), "\r\n");
        assert_eq!(fold("A:1"), "A:1\r\n");
        let exact = "x".repeat(75);
        assert_eq!(fold(&exact), format!("{exact}\r\n"));
        let one_more = "x".repeat(76);
        assert_eq!(fold(&one_more), format!("{}\r\n x\r\n", "x".repeat(75)));
    }

    #[test]
    fn fold_never_splits_multibyte_at_the_fold_point() {
        // 74 ASCII bytes leave one byte free: a 2, 3 or 4-byte char must move down whole.
        for ch in ["é", "€", "😀"] {
            let line = format!("{}{}{}", "x".repeat(74), ch, ch.repeat(40));
            let folded = fold(&line);
            let phys: Vec<&str> = folded.split("\r\n").collect();
            assert_eq!(phys[0], "x".repeat(74), "{ch}");
            assert!(phys[1].starts_with(&format!(" {ch}")));
            assert!(phys.iter().all(|l| l.len() <= 75), "{ch}");
            assert_eq!(unfold(&folded)[0].text, line);
        }
        let long = format!("SUMMARY:{}", "é".repeat(100));
        let folded = fold(&long);
        assert!(folded.split("\r\n").all(|l| l.len() <= 75));
        assert_eq!(unfold(&folded)[0].text, long);
    }

    #[test]
    fn fold_round_trip_keeps_leading_spaces_of_content() {
        let line = format!("NOTE:{} {}", "a".repeat(69), " b".repeat(50));
        assert_eq!(unfold(&fold(&line))[0].text, line);
    }

    #[test]
    fn parse_line_with_quoted_params() {
        let cl = parse_line("dtstart;tzid=\"A:B;C\";x=1,2:2026").unwrap();
        assert_eq!(cl.group, None);
        assert_eq!(cl.name, "DTSTART");
        assert_eq!(cl.param("TZID"), Some("A:B;C"));
        assert_eq!(cl.param("X"), Some("1,2"));
        assert_eq!(cl.param("Y"), None);
        assert_eq!(cl.value, "2026");
    }

    #[test]
    fn parse_line_values() {
        assert_eq!(parse_line("SUMMARY:").unwrap().value, "");
        assert_eq!(parse_line("X-A:a:b;c").unwrap().value, "a:b;c");
        assert_eq!(parse_line("X:a\\,b").unwrap().value, "a\\,b");
        let cl = parse_line("ATTENDEE;MEMBER=\"a\",\"b\";CN=:x").unwrap();
        assert_eq!(cl.param("MEMBER"), Some("a,b"));
        assert_eq!(cl.param("CN"), Some(""));
    }

    #[test]
    fn parse_groups_and_bare_params() {
        let cl = parse_line("item1.EMAIL;type=INTERNET:a@b.c").unwrap();
        assert_eq!(cl.group.as_deref(), Some("item1"));
        assert_eq!(cl.name, "EMAIL");
        assert_eq!(cl.params, [("TYPE".to_string(), "INTERNET".to_string())]);
        let cl = parse_line("TEL;HOME;VOICE:123").unwrap();
        assert_eq!(
            cl.params,
            [
                ("TYPE".to_string(), "HOME".to_string()),
                ("TYPE".to_string(), "VOICE".to_string())
            ]
        );
        assert_eq!(cl.value, "123");
    }

    #[test]
    fn parse_caret_escapes() {
        let cl = parse_line("X;A=x^ny^^z^'q^';B=\"^'^n\";C=^x:v").unwrap();
        assert_eq!(cl.param("A"), Some("x\ny^z\"q\""));
        assert_eq!(cl.param("B"), Some("\"\n"));
        assert_eq!(cl.param("C"), Some("^x"));
    }

    #[test]
    fn parse_line_errors() {
        for bad in [
            "",
            "no colon",
            ":x",
            ".FN:x",
            "a.:x",
            "a.b.FN:x",
            "X;:v",
            "X;A=\"open:v",
            "X;A=b\"c\":v",
            "X;A=1",
            "NAME WITH SPACE:x",
        ] {
            assert!(parse_line(bad).is_err(), "{bad:?}");
        }
    }
}
