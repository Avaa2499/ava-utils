use doc_tests::Home;
use std::path::Path;

fn vcf_path(home: &Home) -> std::path::PathBuf {
    home.path().join("contacts").join("contacts.vcf")
}

fn read_uids(vcf: &Path) -> Vec<String> {
    let content = match std::fs::read_to_string(vcf) {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };
    content
        .lines()
        .filter_map(|l| l.strip_prefix("UID:"))
        .map(|u| u.trim().to_string())
        .collect()
}

fn first_uid(home: &Home) -> String {
    read_uids(&vcf_path(home))
        .into_iter()
        .next()
        .expect("expected at least one UID in vcf")
}

fn json_contains(value: &serde_json::Value, needle: &str) -> bool {
    match value {
        serde_json::Value::String(s) => s.contains(needle),
        serde_json::Value::Array(a) => a.iter().any(|v| json_contains(v, needle)),
        serde_json::Value::Object(o) => o.values().any(|v| json_contains(v, needle)),
        _ => false,
    }
}

// "Add a contact: add <name> [--email <email>]... [--phone <phone>]..."
// File: crates/planning/contacts/manifest.toml
#[test]
fn add_contact_name_only() {
    let home = Home::new();
    let reply = home.run(&["contacts", "add", "Alice"]);
    assert!(reply.ok(), "add name-only should exit 0: {}", reply.stderr);
    assert!(vcf_path(&home).exists(), "vcf file should be created");
    let content = std::fs::read_to_string(vcf_path(&home)).unwrap();
    assert!(content.contains("Alice"), "vcf should contain the name");
}

// "Add a contact: add <name> [--email <email>]... [--phone <phone>]..."
// File: crates/planning/contacts/manifest.toml
#[test]
fn add_contact_with_email_and_phone() {
    let home = Home::new();
    let reply = home.run(&[
        "contacts", "add", "Bob",
        "--email", "bob@example.com",
        "--phone", "+44123456789",
    ]);
    assert!(reply.ok(), "add with email+phone should exit 0: {}", reply.stderr);
    let content = std::fs::read_to_string(vcf_path(&home)).unwrap();
    assert!(content.contains("bob@example.com"), "vcf should contain the email");
    assert!(
        content.contains("123456789"),
        "vcf should contain the phone digits"
    );
}

// "Add a contact: add <name> [--email <email>]... [--phone <phone>]..."
// File: crates/planning/contacts/manifest.toml
#[test]
fn add_contact_odd_characters() {
    let home = Home::new();
    let reply = home.run(&[
        "contacts", "add", "O'Brien-Smith",
        "--email", "ob@test.co.uk",
    ]);
    assert!(reply.ok(), "odd characters should be accepted: {}", reply.stderr);
    let content = std::fs::read_to_string(vcf_path(&home)).unwrap();
    assert!(content.contains("O'Brien-Smith"), "vcf should preserve odd chars");
}

// "Add a contact: add <name> [--email <email>]... [--phone <phone>]..."
// File: crates/planning/contacts/manifest.toml
#[test]
fn add_contact_unicode() {
    let home = Home::new();
    let reply = home.run(&["contacts", "add", "佐藤"]);
    assert!(reply.ok(), "unicode name should be accepted: {}", reply.stderr);
    let content = std::fs::read_to_string(vcf_path(&home)).unwrap();
    assert!(content.contains("佐藤"), "vcf should preserve unicode");
}

// "Contacts whose name or email contains the text (ignoring case), or whose phone contains its digits (at least three): find <text>"
// File: crates/planning/contacts/manifest.toml
#[test]
fn find_by_name_case_insensitive() {
    let home = Home::new();
    home.run(&["contacts", "add", "Alice"]);
    let reply = home.run(&["contacts", "find", "alice"]);
    assert!(reply.ok(), "find should exit 0: {}", reply.stderr);
    let j = reply.json();
    assert!(
        reply.stdout.contains("Alice") || json_contains(&j, "Alice"),
        "find 'alice' should match 'Alice' ignoring case"
    );
}

// "Contacts whose name or email contains the text (ignoring case), or whose phone contains its digits (at least three): find <text>"
// File: crates/planning/contacts/manifest.toml
#[test]
fn find_by_email_case_insensitive() {
    let home = Home::new();
    home.run(&["contacts", "add", "Carol", "--email", "Carol@Example.COM"]);
    let reply = home.run(&["contacts", "find", "carol@example.com"]);
    assert!(reply.ok());
    assert!(
        reply.stdout.contains("Carol") || json_contains(&reply.json(), "Carol"),
        "find should match email ignoring case"
    );
}

// "Contacts whose name or email contains the text (ignoring case), or whose phone contains its digits (at least three): find <text>"
// File: crates/planning/contacts/manifest.toml
#[test]
fn find_by_phone_requires_at_least_three_digits() {
    let home = Home::new();
    home.run(&["contacts", "add", "Dave", "--phone", "123456"]);

    // Fewer than 3 digits in search: phone matching must not apply
    let short = home.run(&["contacts", "find", "12"]);
    assert!(short.ok());
    assert!(
        !short.stdout.contains("Dave") && !json_contains(&short.json(), "Dave"),
        "2 digits should not trigger phone match"
    );

    // 3 or more digits: phone matching should apply
    let long = home.run(&["contacts", "find", "123"]);
    assert!(long.ok());
    assert!(
        long.stdout.contains("Dave") || json_contains(&long.json(), "Dave"),
        "3 digits should match phone"
    );
}

// "Contacts whose name or email contains the text (ignoring case), or whose phone contains its digits (at least three): find <text>"
// File: crates/planning/contacts/manifest.toml
#[test]
fn find_on_empty_store() {
    let home = Home::new();
    let reply = home.run(&["contacts", "find", "anyone"]);
    assert!(reply.ok(), "find on empty store should exit 0: {}", reply.stderr);
    assert!(
        !reply.stdout.contains("anyone") || reply.json().to_string() == "[]",
        "should return no contacts"
    );
}

// "Contacts whose name or email contains the text (ignoring case), or whose phone contains its digits (at least three): find <text>"
// File: crates/planning/contacts/manifest.toml
#[test]
fn find_among_multiple_contacts() {
    let home = Home::new();
    home.run(&["contacts", "add", "Ivy", "--email", "ivy@test.com"]);
    home.run(&["contacts", "add", "Jack", "--email", "jack@test.com"]);
    let reply = home.run(&["contacts", "find", "Ivy"]);
    assert!(reply.ok());
    let out = reply.stdout.clone();
    let j = reply.json();
    assert!(
        out.contains("Ivy") || json_contains(&j, "Ivy"),
        "should find Ivy"
    );
    assert!(
        !out.contains("Jack") && !json_contains(&j, "Jack"),
        "should not return Jack"
    );
}

// "Change a contact by UID; a given list replaces all old values: change <uid> [--name <name>] [--email <email>]... [--phone <phone>]..."
// File: crates/planning/contacts/manifest.toml
#[test]
fn change_replaces_all_old_emails() {
    let home = Home::new();
    home.run(&["contacts", "add", "Frank", "--email", "old@example.com"]);
    let uid = first_uid(&home);
    let reply = home.run(&["contacts", "change", &uid, "--email", "new@example.com"]);
    assert!(reply.ok(), "change should exit 0: {}", reply.stderr);
    let content = std::fs::read_to_string(vcf_path(&home)).unwrap();
    assert!(content.contains("new@example.com"), "new email should be present");
    assert!(
        !content.contains("old@example.com"),
        "old email must be gone (replaced, not appended)"
    );
}

// "Delete one contact by UID (only when asked): delete <uid>"
// File: crates/planning/contacts/manifest.toml
// "permanent = true"
// File: crates/planning/contacts/manifest.toml
#[test]
fn delete_without_yes_does_not_delete() {
    let home = Home::new();
    home.run(&["contacts", "add", "Grace"]);
    let uid = first_uid(&home);
    let vcf_before = std::fs::read_to_string(vcf_path(&home)).unwrap();
    let reply = home.run(&["contacts", "delete", &uid]);
    // permanent command without confirmation must not succeed
    assert!(!reply.ok(), "delete without yes should not exit 0");
    let vcf_after = std::fs::read_to_string(vcf_path(&home)).unwrap();
    assert_eq!(vcf_before, vcf_after, "vcf must be unchanged after refused delete");
}

// "Delete one contact by UID (only when asked): delete <uid>"
// File: crates/planning/contacts/manifest.toml
// "The terminal and GUI ask for Ava's yes only for `file-mover delete`, `notes delete`, `contacts delete` and `playback-log delete`."
// File: docs/rules.md
#[test]
fn delete_with_yes_succeeds() {
    let home = Home::new();
    home.run(&["contacts", "add", "Hank"]);
    let uid = first_uid(&home);
    let reply = home.run_with_input(&["contacts", "delete", &uid], "y\n");
    assert!(reply.ok(), "delete with yes should exit 0: {}", reply.stderr);
}
