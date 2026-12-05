//! Reads the text of the crate list (docs/crate-list.md) into crates and feedback arrows.

/// One `- **name**: description ← uses` line under a `## Tier N` heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crate {
    pub name: String,
    /// What goes in → what comes out: the text between `:` and `←`.
    pub description: String,
    /// The tier of the heading the crate is listed under.
    pub tier: u32,
    /// Names after `←`, empty if there is no `←`.
    pub uses: Vec<String>,
    /// 1-based line number in the file.
    pub line: usize,
}

/// One `- source ⇢ target: why` line in the `## Feedback arrows` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feedback {
    pub target: String,
    /// The whole arrow, as written after `- `.
    pub text: String,
    pub line: usize,
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub crates: Vec<Crate>,
    pub feedback: Vec<Feedback>,
    /// Each `## Tier N` heading's own words after `Tier N`, e.g. "needs nothing but you".
    pub tier_titles: Vec<(u32, String)>,
    /// Lines that could not be read; each is a finished message.
    pub problems: Vec<String>,
}

enum Section {
    /// Before the first `##` heading, or under a heading we don't know.
    Other,
    Tier(u32),
    Feedback,
}

pub fn parse(text: &str) -> Parsed {
    let mut out = Parsed::default();
    let mut section = Section::Other;

    for (i, raw) in text.lines().enumerate() {
        let line_no = i + 1;
        let line = raw.trim();

        if let Some(heading) = line.strip_prefix("## ") {
            section = section_of(heading.trim());
            if let Section::Tier(n) = section {
                let title = heading.trim()[format!("Tier {n}").len()..]
                    .trim_start_matches([':', ' '])
                    .trim();
                out.tier_titles.push((n, title.to_string()));
            }
            continue;
        }

        match section {
            Section::Tier(tier) => {
                if let Some(rest) = line.strip_prefix("- **") {
                    match parse_crate(rest, tier, line_no) {
                        Some(c) => out.crates.push(c),
                        None => out
                            .problems
                            .push(format!("line {line_no}: cannot read crate line: {line}")),
                    }
                }
            }
            Section::Feedback => {
                if line.starts_with("- ") {
                    match parse_feedback(line, line_no) {
                        Some(f) => out.feedback.push(f),
                        None => out.problems.push(format!(
                            "line {line_no}: cannot read feedback arrow (no target after ⇢): {line}"
                        )),
                    }
                }
            }
            Section::Other => {
                if line.starts_with("- **") {
                    out.problems.push(format!(
                        "line {line_no}: crate line is not under a `## Tier N` heading: {line}"
                    ));
                }
            }
        }
    }
    out
}

fn section_of(heading: &str) -> Section {
    if heading.to_lowercase().starts_with("feedback arrows") {
        return Section::Feedback;
    }
    if let Some(rest) = heading.strip_prefix("Tier ") {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse() {
            return Section::Tier(n);
        }
    }
    Section::Other
}

/// `rest` is the crate line after `- **`.
fn parse_crate(rest: &str, tier: u32, line: usize) -> Option<Crate> {
    let (name, after) = rest.split_once("**")?;
    let name = name.trim();
    if name.is_empty() || !after.starts_with(':') {
        return None;
    }
    let body = &after[1..];
    let description = body.rsplit_once('←').map_or(body, |(d, _)| d).trim();
    // The uses list is whatever follows the last `←` on the line.
    let uses = match after.rsplit_once('←') {
        Some((_, list)) => list
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect(),
        None => Vec::new(),
    };
    Some(Crate {
        name: name.to_string(),
        description: description.to_string(),
        tier,
        uses,
        line,
    })
}

fn parse_feedback(line: &str, line_no: usize) -> Option<Feedback> {
    let (_, after) = line.split_once('⇢')?;
    let target = after.split(':').next().unwrap_or("").trim();
    if target.is_empty() {
        return None;
    }
    Some(Feedback {
        target: target.to_string(),
        text: line[2..].trim().to_string(),
        line: line_no,
    })
}
