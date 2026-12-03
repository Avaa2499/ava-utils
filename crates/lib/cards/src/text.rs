//! TEXT value escaping (RFC 5545 3.3.11, RFC 6350 3.4) and structured values.

/// Undoes TEXT escaping (`\\`, `\;`, `\,`, `\n`, `\N`). Any other escaped character is
/// kept without its backslash; a trailing lone backslash is kept.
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

/// TEXT escaping for property values. Line breaks (CRLF, LF or a lone CR) become `\n`.
pub fn escape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {
                chars.next_if_eq(&'\n');
                out.push_str("\\n");
            }
            c => out.push(c),
        }
    }
    out
}

/// Splits a structured value (like vCard N or ADR, or iCalendar REQUEST-STATUS) on
/// unescaped `;`, then unescapes each part. An empty value gives one empty part.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_specials() {
        assert_eq!(escape("a,b;c\\d\ne"), "a\\,b\\;c\\\\d\\ne");
        assert_eq!(escape(""), "");
        assert_eq!(escape("é ü 😀:"), "é ü 😀:");
    }

    #[test]
    fn escape_line_breaks() {
        assert_eq!(escape("a\r\nb"), "a\\nb");
        assert_eq!(escape("a\rb"), "a\\nb");
        assert_eq!(escape("a\n\nb"), "a\\n\\nb");
        assert_eq!(escape("a\r\n\r\n"), "a\\n\\n");
    }

    #[test]
    fn unescape_specials() {
        assert_eq!(unescape("a\\,b\\;c\\\\d\\ne\\Nf"), "a,b;c\\d\ne\nf");
        assert_eq!(unescape(""), "");
        assert_eq!(unescape("end\\"), "end\\");
        assert_eq!(unescape("\\:x"), ":x");
        assert_eq!(unescape("\\\\n"), "\\n");
    }

    #[test]
    fn escape_round_trip() {
        for s in ["", "plain", "a, b; c\\d\nnext", "\\\\;;,,\n\n", "ü,é;😀"] {
            assert_eq!(unescape(&escape(s)), s);
        }
    }

    #[test]
    fn structured_split() {
        assert_eq!(
            split_structured("Doe\\;Jr;John;;;"),
            ["Doe;Jr", "John", "", "", ""]
        );
        assert_eq!(split_structured(""), [""]);
        assert_eq!(split_structured(";"), ["", ""]);
        assert_eq!(split_structured("a\\,b;c\\nd"), ["a,b", "c\nd"]);
        assert_eq!(split_structured("a\\\\;b"), ["a\\", "b"]);
        assert_eq!(split_structured("tail\\"), ["tail\\"]);
    }
}
