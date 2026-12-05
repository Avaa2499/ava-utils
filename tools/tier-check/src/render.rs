//! Writes docs/crates.md from the parsed crate list.

use crate::parse::Parsed;

pub fn crates_md(parsed: &Parsed) -> String {
    let mut out = String::from(
        "# Crates\n\n\
         Generated from [crate-list.md](crate-list.md) by `just crates`. Edit that file, not this one.\n\n\
         Each crate's name, what goes in → what comes out, and its dependencies. \
         A crate's tier is one below the deepest crate it uses, so every arrow points down. \
         No circular dependencies, unless absolutely necessary: then the loop is a declared \
         feedback arrow, listed at the end.\n",
    );
    let mut tiers: Vec<u32> = parsed.crates.iter().map(|c| c.tier).collect();
    tiers.sort_unstable();
    tiers.dedup();
    for tier in tiers {
        let title = parsed
            .tier_titles
            .iter()
            .find(|(n, t)| *n == tier && !t.is_empty())
            .map_or(String::new(), |(_, t)| format!(": {t}"));
        out.push_str(&format!("\n## Tier {tier}{title}\n"));
        for c in parsed.crates.iter().filter(|c| c.tier == tier) {
            let users: Vec<&str> = parsed
                .crates
                .iter()
                .filter(|u| u.uses.contains(&c.name))
                .map(|u| u.name.as_str())
                .collect();
            out.push_str(&format!(
                "\n### {}\n\n- **Description:** {}\n- **Depends on:** {}\n- **Depended on by:** {}\n",
                c.name,
                c.description,
                list(&c.uses.iter().map(String::as_str).collect::<Vec<_>>()),
                list(&users),
            ));
        }
    }
    if !parsed.feedback.is_empty() {
        out.push_str(
            "\n## Feedback arrows\n\n\
             Declared loops: one-way, never wait for an answer, fire only when something changed. \
             They don't count towards tiers.\n\n",
        );
        for f in &parsed.feedback {
            out.push_str(&format!("- {}\n", f.text));
        }
    }
    out
}

fn list(names: &[&str]) -> String {
    if names.is_empty() {
        "None.".into()
    } else {
        names.join(", ")
    }
}
