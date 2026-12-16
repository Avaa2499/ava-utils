//! Black-box integration tests for the `contacts` crate of ava-utils,
//! based only on its documented behaviour.

use doc_tests::Home;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

/// Default card file: the `file` setting's default "contacts.vcf",
/// "relative to the data folder"; the data folder is the crate's own
/// folder named after the crate, inside the install folder (AU_HOME).
fn vcf_path(home: &Home) -> PathBuf {
    home.path().join("contacts").join("contacts.vcf")
}

fn vcf_text(home: &Home) -> Option<String> {
    fs::read_to_string(vcf_path(home)).ok()
}

/// Reads the UID of the (first) card in the .vcf file on disk. vCard
/// cards carry a UID property, which is what `change` and `delete` take.
fn uid_from_vcf(home: &Home) -> String {
    let text = vcf_text(home).expect("contacts.vcf should exist after an add");
    for line in text.lines() {
        if line.trim().to_ascii_uppercase().starts_with("UID:") {
            if let Some((_, value)) = line.split_once(':') {
                return value.trim().to_string();
            }
        }
    }
    panic!("no UID line found in contacts.vcf");
}

fn contains_value_ci(value: &Value, lower_needle: &str) -> bool {
    match value {
        Value::String(s) => s.to_lowercase().contains(lower_needle),
        Value::Array(items) => items.iter().any(|v| contains_value_ci(v, lower_needle)),
        Value::Object(map) => map.values().any(|v| contains_value_ci(v, lower_needle)),
        _ => false,
    }
}

/// True if the reply's stdout mentions the needle, either as plain text
/// or anywhere inside the parsed JSON (field names are not documented,
/// so values are searched by content, not by field).
fn mentions_ci(reply: &doc_tests::Reply, needle: &str) -> bool {
    let lower = needle.to_lowercase();
    if let Ok(parsed) = serde_json::from_str::<Value>(&reply.stdout) {
        if contains_value_ci(&parsed, &lower) {
            return true;
        }
    }
    reply.stdout.to_lowercase().contains(&lower)
}

// crates/planning/contacts/manifest.toml: "Add a contact: add <name> [--email <email>]... [--phone <phone>]..."
#[test]
fn add_with_two_emails_and_two_phones() {
    let home = Home::new();
    let add = home.run(&[
        "contacts",
        "add",
        "Dana Detail",
        "--email",
        "dana@work.example",
        "--email",
        "dana@home.example",
        "--phone",
        "111-222-3333",
        "--phone",
        "444-555-6666",
    ]);
    assert!(add.ok(), "add failed: {}", add.stderr);
    assert!(mentions_ci(&add, "Dana Detail"));
    for (query, label) in [
        ("dana@work.example", "first email"),
        ("dana@home.example", "second email"),
        ("1112223333", "first phone"),
        ("4445556666", "second phone"),
    ] {
        let found = home.run(&["contacts", "find", query]);
        assert!(found.ok(), "find by {label} failed: {}", found.stderr);
        assert!(
            mentions_ci(&found, "Dana Detail"),
            "find by {label} did not return the contact"
        );
    }
}

// crates/planning/contacts/manifest.toml: "Contacts whose name or email contains the text (ignoring case), or whose phone contains its digits (at least three): find <text>"
#[test]
fn find_by_name_and_by_email_ignoring_case() {
    let home = Home::new();
    let add = home.run(&[
        "contacts",
        "add",
        "Casey Jones",
        "--email",
        "casey.jones@Example.COM",
    ]);
    assert!(add.ok(), "add failed: {}", add.stderr);

    let by_name = home.run(&["contacts", "find", "casey jones"]);
    assert!(by_name.ok(), "find by name failed: {}", by_name.stderr);
    assert!(mentions_ci(&by_name, "Casey Jones"));

    let by_email = home.run(&["contacts", "find", "CASEY.JONES"]);
    assert!(by_email.ok(), "find by email failed: {}", by_email.stderr);
    assert!(mentions_ci(&by_email, "Casey Jones"));
}

// crates/planning/contacts/manifest.toml: "Contacts whose name or email contains the text (ignoring case), or whose phone contains its digits (at least three): find <text>"
#[test]
fn find_by_phone_digits_needs_at_least_three() {
    let home = Home::new();
    let add = home.run(&[
        "contacts",
        "add",
        "Bob Dial",
        "--email",
        "bob@example.com",
        "--phone",
        "555-867-5309",
    ]);
    assert!(add.ok(), "add failed: {}", add.stderr);

    let hit = home.run(&["contacts", "find", "8675309"]);
    assert!(hit.ok(), "find by phone digits failed: {}", hit.stderr);
    assert!(mentions_ci(&hit, "Bob Dial"));

    // "53" has only two digits, so phone matching must not apply; the
    // name and the email contain no "53", so the contact must not match.
    let miss = home.run(&["contacts", "find", "53"]);
    assert!(!mentions_ci(&miss, "Bob Dial"), "a two-digit query matched via phone");
}

// docs/rules.md: "A crate's answer depends only on what it is asked and how things are right now, never on who asked before."
#[test]
fn find_reflects_current_state() {
    let home = Home::new();
    let first = home.run(&[
        "contacts",
        "add",
        "Alice Now",
        "--email",
        "alice@example.org",
    ]);
    assert!(first.ok(), "add failed: {}", first.stderr);

    let before = home.run(&["contacts", "find", "alice@example.org"]);
    assert!(before.ok(), "find failed: {}", before.stderr);
    assert!(mentions_ci(&before, "Alice Now"));

    let other = home.run(&[
        "contacts",
        "add",
        "Bob Later",
        "--email",
        "bob@example.org",
    ]);
    assert!(other.ok(), "second add failed: {}", other.stderr);

    let after = home.run(&["contacts", "find", "alice@example.org"]);
    assert!(after.ok(), "find failed: {}", after.stderr);
    assert!(mentions_ci(&after, "Alice Now"));
    assert!(!mentions_ci(&after, "Bob Later"));
}

// crates/planning/contacts/manifest.toml: "Change a contact by UID; a given list replaces all old values: change <uid> [--name <name>] [--email <email>]... [--phone <phone>]..."
#[test]
fn change_by_uid_replaces_all_old_values() {
    let home = Home::new();
    let add = home.run(&[
        "contacts",
        "add",
        "Chris Old",
        "--email",
        "chris@old.example",
        "--phone",
        "123-456-7890",
    ]);
    assert!(add.ok(), "add failed: {}", add.stderr);
    let uid = uid_from_vcf(&home);

    let change = home.run(&[
        "contacts",
        "change",
        uid.as_str(),
        "--name",
        "Chris New",
        "--email",
        "chris@new.example",
        "--phone",
        "987-654-3210",
    ]);
    assert!(change.ok(), "change failed: {}", change.stderr);

    let vcf = vcf_text(&home).expect("contacts.vcf should still exist after change");
    assert!(vcf.contains("Chris New"), "new name not in the card file");
    assert!(vcf.contains("chris@new.example"), "new email not in the card file");
    assert!(vcf.contains("987-654-3210"), "new phone not in the card file");
    assert!(!vcf.contains("Chris Old"), "old name still in the card file");
    assert!(!vcf.contains("chris@old.example"), "old email still in the card file");
    assert!(
        !vcf.contains("123-456-7890"),
        "old phone still in the card file"
    );

    let by_new_name = home.run(&["contacts", "find", "Chris New"]);
    assert!(by_new_name.ok(), "find after change failed: {}", by_new_name.stderr);
    assert!(mentions_ci(&by_new_name, "chris@new.example"));
    assert!(mentions_ci(&by_new_name, "987-654-3210"));

    // The old values are gone: neither the old email nor the old phone
    // (whose digits formed a valid >= 3 digit query) matches any more.
    let by_old_email = home.run(&["contacts", "find", "chris@old.example"]);
    assert!(!mentions_ci(&by_old_email, "Chris New"));
    let by_old_phone = home.run(&["contacts", "find", "1234567890"]);
    assert!(
        !mentions_ci(&by_old_phone, "Chris"),
        "a search by the old phone number still finds the contact: {}",
        by_old_phone.stdout
    );
    let by_new_phone = home.run(&["contacts", "find", "9876543210"]);
    assert!(
        mentions_ci(&by_new_phone, "Chris New"),
        "a search by the new phone number must find the contact: {} {}",
        by_new_phone.stdout,
        by_new_phone.stderr
    );
}

// docs/architecture.md: "Errors are sent back as messages and never crash the crate."
#[test]
fn change_with_unknown_uid_reports_error_and_crate_keeps_working() {
    let home = Home::new();
    let add = home.run(&[
        "contacts",
        "add",
        "Steady Eddie",
        "--email",
        "eddie@example.net",
    ]);
    assert!(add.ok(), "add failed: {}", add.stderr);

    let bad = home.run(&[
        "contacts",
        "change",
        "00000000-0000-0000-0000-000000000000",
        "--name",
        "Nobody",
    ]);
    assert!(!bad.ok(), "changing an unknown UID should fail");

    let still = home.run(&[
        "contacts",
        "add",
        "Still Working",
        "--email",
        "still@example.net",
    ]);
    assert!(
        still.ok(),
        "crate stopped working after an error: {}",
        still.stderr
    );

    let found = home.run(&["contacts", "find", "Steady Eddie"]);
    assert!(mentions_ci(&found, "Steady Eddie"));
}

// docs/rules.md: "The terminal and GUI ask for Ava's yes only for `file-mover delete`, `notes delete`, `contacts delete` and `playback-log delete`. The visitor sends these jobs only after a yes."
#[test]
fn delete_without_a_yes_deletes_nothing() {
    let home = Home::new();
    let add = home.run(&[
        "contacts",
        "add",
        "Pat Keep",
        "--email",
        "pat@example.io",
    ]);
    assert!(add.ok(), "add failed: {}", add.stderr);
    let uid = uid_from_vcf(&home);

    let _ = home.run(&["contacts", "delete", uid.as_str()]);

    let vcf = vcf_text(&home).expect("contacts.vcf should still exist");
    assert!(vcf.contains("Pat Keep"), "contact was deleted without a yes");
    let found = home.run(&["contacts", "find", "Pat Keep"]);
    assert!(mentions_ci(&found, "Pat Keep"), "contact vanished without a yes");
}

// crates/planning/contacts/manifest.toml: "Delete one contact by UID (only when asked): delete <uid>"
#[test]
fn delete_with_a_yes_removes_the_contact() {
    let home = Home::new();
    let add = home.run(&[
        "contacts",
        "add",
        "Quinn Gone",
        "--email",
        "quinn@example.dev",
    ]);
    assert!(add.ok(), "add failed: {}", add.stderr);
    let uid = uid_from_vcf(&home);

    let deleted = home.run_with_input(&["contacts", "delete", uid.as_str()], "y\n");
    assert!(deleted.ok(), "delete with a yes failed: {}", deleted.stderr);

    let found = home.run(&["contacts", "find", "Quinn Gone"]);
    assert!(!mentions_ci(&found, "Quinn Gone"), "contact still found after delete");
    if let Some(vcf) = vcf_text(&home) {
        assert!(!vcf.contains("Quinn Gone"), "deleted contact still in the card file");
        assert!(
            vcf.contains("BEGIN:VCARD") || vcf.trim().is_empty(),
            "card file left in a broken state"
        );
    }
}

// crates/planning/contacts/manifest.toml: "Add a contact: add <name> [--email <email>]... [--phone <phone>]..."
#[test]
fn two_contacts_with_the_same_name_are_both_found() {
    let home = Home::new();
    let one = home.run(&[
        "contacts",
        "add",
        "Lee Twin",
        "--email",
        "lee1@example.com",
    ]);
    assert!(one.ok(), "first add failed: {}", one.stderr);
    let two = home.run(&[
        "contacts",
        "add",
        "Lee Twin",
        "--email",
        "lee2@example.com",
    ]);
    assert!(two.ok(), "second add failed: {}", two.stderr);

    let found = home.run(&["contacts", "find", "Lee Twin"]);
    assert!(found.ok(), "find failed: {}", found.stderr);
    assert!(
        mentions_ci(&found, "lee1@example.com"),
        "first Lee Twin missing from find results"
    );
    assert!(
        mentions_ci(&found, "lee2@example.com"),
        "second Lee Twin missing from find results"
    );
}

// crates/planning/contacts/manifest.toml: "Contacts whose name or email contains the text (ignoring case), or whose phone contains its digits (at least three): find <text>"
#[test]
fn find_handles_unicode_and_odd_characters() {
    let home = Home::new();
    let add = home.run(&[
        "contacts",
        "add",
        "Zoë Müller-Ñúñez",
        "--email",
        "zoe+tag@example.coop",
        "--phone",
        "030 1234 567",
    ]);
    assert!(add.ok(), "add of a unicode name failed: {}", add.stderr);

    // The stored spelling is found as-is.
    let exact = home.run(&["contacts", "find", "Müller-Ñúñez"]);
    assert!(exact.ok(), "find with unicode text failed: {}", exact.stderr);
    assert!(mentions_ci(&exact, "zoë müller-ñúñez"));

    // Case-insensitive matching must also hold for unicode letters.
    let upper = home.run(&["contacts", "find", "MÜLLER"]);
    assert!(upper.ok(), "find with uppercased unicode failed: {}", upper.stderr);
    assert!(mentions_ci(&upper, "zoë müller-ñúñez"));

    // Odd characters in the email still match by substring.
    let by_email = home.run(&["contacts", "find", "zoe+tag"]);
    assert!(by_email.ok(), "find with + in the query failed: {}", by_email.stderr);
    assert!(mentions_ci(&by_email, "zoe+tag@example.coop"));

    // Digits pulled out of a space-grouped phone still match (>= 3 digits).
    let by_phone = home.run(&["contacts", "find", "1234567"]);
    assert!(by_phone.ok(), "find by phone digits failed: {}", by_phone.stderr);
    assert!(mentions_ci(&by_phone, "zoë müller-ñúñez"));
}

// crates/planning/contacts/manifest.toml: "Add a contact: add <name> [--email <email>]... [--phone <phone>]..."
#[test]
fn add_without_a_name_is_rejected() {
    let home = Home::new();
    let no_args = home.run(&["contacts", "add"]);
    assert!(!no_args.ok(), "add with no arguments should fail");
    let only_flags = home.run(&["contacts", "add", "--email", "ghost@example.com"]);
    assert!(!only_flags.ok(), "add without a name should fail");

    if let Some(vcf) = vcf_text(&home) {
        assert!(
            !vcf.contains("ghost@example.com"),
            "a nameless contact was written to disk"
        );
    }
    let found = home.run(&["contacts", "find", "ghost"]);
    assert!(
        !mentions_ci(&found, "ghost@example.com"),
        "a nameless contact is findable"
    );
}

// crates/planning/contacts/README.md: "Standard contact cards (vCard), in a local file."
#[test]
fn cards_are_stored_as_vcard_in_a_local_file() {
    let home = Home::new();
    let add = home.run(&[
        "contacts",
        "add",
        "Vera Card",
        "--email",
        "vera@example.net",
        "--phone",
        "999-888-7777",
    ]);
    assert!(add.ok(), "add failed: {}", add.stderr);

    let vcf = vcf_text(&home).expect(
        "contacts.vcf should exist in the contacts data folder",
    );
    assert!(vcf.contains("BEGIN:VCARD"), "card file is not vCard format");
    assert!(vcf.contains("END:VCARD"), "card file is not vCard format");
    assert!(vcf.contains("Vera Card"), "name not in the card file");
    assert!(vcf.contains("vera@example.net"), "email not in the card file");
    let digits: String = vcf.chars().filter(|c| c.is_ascii_digit()).collect();
    assert!(
        digits.contains("9998887777"),
        "phone number not in the card file"
    );
}
