use crate::check::check;
use crate::parse::parse;

fn fails(text: &str) -> Vec<String> {
    check(&parse(text))
}

const GOOD: &str = "\
# Crate tiers

Intro text with a ← that is not a crate line.

## Tier 0: needs nothing

- **a**: x → y
- **b**: x → y

## Tier 1

- **c**: x → y ← a
- **d**: x → y ← a, b

## Tier 2

- **e**: x → y ← c, b

## Feedback arrows

Some text.

- helper library (any crate) ⇢ e: why
";

#[test]
fn correct_file_passes() {
    let parsed = parse(GOOD);
    assert_eq!(parsed.crates.len(), 5);
    assert_eq!(parsed.feedback.len(), 1);
    assert_eq!(parsed.feedback[0].target, "e");
    assert_eq!(parsed.crates[3].uses, vec!["a", "b"]);
    assert_eq!(check(&parsed), Vec::<String>::new());
}

#[test]
fn wrong_tier_is_reported() {
    // e uses c (tier 1), so e belongs in tier 2, not tier 3.
    let text = GOOD.replace("## Tier 2", "## Tier 3");
    let f = fails(&text);
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(
        f[0].contains("crate e") && f[0].contains("should be tier 2"),
        "{f:?}"
    );
}

#[test]
fn crate_too_high_for_using_nothing_is_reported() {
    let text = GOOD.replace("- **d**: x → y ← a, b", "- **d**: x → y");
    let f = fails(&text);
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(
        f[0].contains("crate d") && f[0].contains("should be tier 0"),
        "{f:?}"
    );
}

#[test]
fn unknown_name_is_reported() {
    let text = GOOD.replace("← c, b", "← c, zzz");
    let f = fails(&text);
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(
        f[0].contains("crate e") && f[0].contains("unknown crate zzz"),
        "{f:?}"
    );
}

#[test]
fn duplicate_is_reported() {
    let text = GOOD.replace("- **b**: x → y\n", "- **b**: x → y\n- **a**: again\n");
    let f = fails(&text);
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(
        f[0].contains("crate a") && f[0].contains("listed twice"),
        "{f:?}"
    );
}

#[test]
fn circle_is_reported() {
    // a uses e, e uses c, c uses a.
    let text = GOOD.replace("- **a**: x → y", "- **a**: x → y ← e");
    let f = fails(&text);
    let circles: Vec<_> = f.iter().filter(|l| l.starts_with("circle")).collect();
    assert_eq!(circles.len(), 1, "{f:?}");
    for name in ["a", "c", "e"] {
        assert!(circles[0].contains(name), "{f:?}");
    }
    assert!(!circles[0].contains(" d"), "{f:?}");
}

#[test]
fn self_use_is_a_circle() {
    let text = GOOD.replace("- **b**: x → y", "- **b**: x → y ← b");
    let f = fails(&text);
    assert!(f.contains(&"circle: b ← b".to_string()), "{f:?}");
}

#[test]
fn bad_feedback_target_is_reported() {
    let text = GOOD.replace("⇢ e:", "⇢ nobody:");
    let f = fails(&text);
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(
        f[0].contains("feedback arrow") && f[0].contains("nobody"),
        "{f:?}"
    );
}

#[test]
fn feedback_arrows_do_not_count_towards_tiers() {
    // A feedback arrow from e back to a must not lift a out of tier 0.
    let text = GOOD.replace("- helper library (any crate) ⇢ e: why", "- e ⇢ a: learns");
    assert_eq!(fails(&text), Vec::<String>::new());
}

#[test]
fn real_tiers_md_passes() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/crate-list.md");
    let text = std::fs::read_to_string(path).expect("read the repo's crate list");
    let parsed = parse(&text);
    assert!(!parsed.crates.is_empty());
    assert_eq!(check(&parsed), Vec::<String>::new());
}

#[test]
fn crates_md_is_up_to_date() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/");
    let list = std::fs::read_to_string(format!("{dir}crate-list.md")).expect("read crate-list.md");
    let md = std::fs::read_to_string(format!("{dir}crates.md")).expect("read crates.md");
    assert!(
        md == crate::render::crates_md(&parse(&list)),
        "docs/crates.md is out of date: run `just crates`"
    );
}

#[test]
fn crates_md_lists_both_directions() {
    let text = "## Tier 0\n- **a**: x → y\n## Tier 1\n- **b**: y → z ← a\n";
    let md = crate::render::crates_md(&parse(text));
    assert!(
        md.contains(
            "### a\n\n- **Description:** x → y\n- **Depends on:** None.\n- **Depended on by:** b\n"
        ),
        "{md}"
    );
    assert!(
        md.contains(
            "### b\n\n- **Description:** y → z\n- **Depends on:** a\n- **Depended on by:** None.\n"
        ),
        "{md}"
    );
}
