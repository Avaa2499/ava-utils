//! Turning the arguments box into a list, the way a shell would.

/// Split on spaces, the way the POSIX shell does. Single or double quotes keep spaces inside
/// one argument. Outside quotes a backslash keeps the next character as it is. Inside single
/// quotes nothing is escaped. Inside double quotes a backslash escapes only `$`, a backtick,
/// `"`, `\` and a newline; before any other character it stays.
pub fn split(text: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_arg = false;
    let mut quote: Option<char> = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '\'' | '"') => {
                quote = Some(c);
                in_arg = true;
            }
            (Some('\''), c) => current.push(c),
            (Some('"'), '\\') => {
                let next = chars.next().ok_or("the arguments end with a lone \\")?;
                match next {
                    '\n' => {}
                    '$' | '`' | '"' | '\\' => current.push(next),
                    _ => {
                        current.push('\\');
                        current.push(next);
                    }
                }
                in_arg = true;
            }
            (_, '\\') => {
                let next = chars.next().ok_or("the arguments end with a lone \\")?;
                current.push(next);
                in_arg = true;
            }
            (None, c) if c.is_whitespace() => {
                if in_arg {
                    args.push(std::mem::take(&mut current));
                    in_arg = false;
                }
            }
            (_, c) => {
                current.push(c);
                in_arg = true;
            }
        }
    }
    if let Some(q) = quote {
        return Err(format!("a {q} quote is never closed"));
    }
    if in_arg {
        args.push(current);
    }
    Ok(args)
}

/// The usage part of a command's help, without the command's name:
/// "Save a new note: create <title> <body>" gives "<title> <body>".
pub fn hint(command: &str, help: &str) -> String {
    let usage = help.rsplit_once(": ").map_or("", |(_, usage)| usage).trim();
    match usage.strip_prefix(command) {
        Some(rest) if rest.is_empty() || rest.starts_with(char::is_whitespace) => {
            rest.trim_start().to_string()
        }
        _ => usage.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_like_a_shell() {
        assert_eq!(split("").unwrap(), Vec::<String>::new());
        assert_eq!(split("  a  b ").unwrap(), ["a", "b"]);
        assert_eq!(
            split(r#"shopping "eggs, milk""#).unwrap(),
            ["shopping", "eggs, milk"]
        );
        assert_eq!(
            split(r#"'it''s' "say \"hi\"""#).unwrap(),
            ["its", "say \"hi\""]
        );
        assert_eq!(split(r"a\ b ''").unwrap(), ["a b", ""]);
        assert!(split("\"open").unwrap_err().contains("never closed"));
        assert!(split("end\\").is_err());
    }

    #[test]
    fn inside_double_quotes_a_backslash_escapes_only_five_characters() {
        assert_eq!(
            split(r#"find "C:\path\to""#).unwrap(),
            ["find", r"C:\path\to"]
        );
        assert_eq!(split(r#"find "\d+\.txt""#).unwrap(), ["find", r"\d+\.txt"]);
        assert_eq!(
            split(r#""a\\b" "\$x" "\`x" "a\"b""#).unwrap(),
            [r"a\b", "$x", "`x", r#"a"b"#]
        );
        assert_eq!(split(r#""ends\\""#).unwrap(), [r"ends\"]);
        assert_eq!(split(r#"'\d' "C:\new""#).unwrap(), [r"\d", r"C:\new"]);
    }

    #[test]
    fn hint_is_the_usage_without_the_command() {
        assert_eq!(
            hint("create", "Save a new note: create <title> <body>"),
            "<title> <body>"
        );
        assert_eq!(hint("list", "List schedules: list"), "");
        assert_eq!(hint("list", "List schedules: listing <x>"), "listing <x>");
        assert_eq!(hint("get", "no usage here"), "");
    }
}
