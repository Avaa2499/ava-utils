use doc_tests::Home;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn setup() -> (Home, PathBuf) {
    let home = Home::new();
    let data_dir = home.path().join("contacts-test");
    fs::create_dir_all(&data_dir).unwrap();

    let file = data_dir.join("contacts.vcf");
    let config = format!(
        "[contacts]\nfile = {:?}\n",
        file.to_string_lossy().as_ref()
    );
    fs::write(home.path().join("config.toml"), config).unwrap();

    (home, file)
}

fn contains_json_string(value: &Value, target: &str) -> bool {
    match value {
        Value::String(s) => s == target,
        Value::Array(values) => values.iter().any(|value| contains_json_string(value, target)),
        Value::Object(values) => values.values().any(|value| contains_json_string(value, target)),
        _ => false,
    }
}

fn uid_from_reply(reply: &Value, file: &Path) -> String {
    let card = fs::read_to_string(file).unwrap();
    let uid = card
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find_map(|(property, value)| {
            let property = property
                .rsplit('.')
                .next()
                .unwrap_or(property)
                .split(';')
                .next()
                .unwrap_or(property);
            property
                .eq_ignore_ascii_case("UID")
                .then(|| value.trim().to_owned())
        })
        .expect("the contact card should contain a UID");

    assert!(
        contains_json_string(reply, &uid),
        "the add reply should include the UID found in the contact card"
    );
    uid
}

// "Standard contact cards (vCard), in a local file." — `crates/planning/contacts/README.md`
#[test]
fn add_persists_a_contact_card() {
    let (home, file) = setup();

    let reply = home.run(&[
        "contacts",
        "add",
        "Ada Lovelace",
        "--email",
        "ada@example.test",
        "--phone",
        "+44 20 7946 0958",
    ]);

    assert!(reply.ok());
    assert!(reply.stdout.contains("Ada Lovelace"));
    assert!(reply.stdout.contains("ada@example.test"));
    assert!(reply.stdout.contains("+44 20 7946 0958"));

    let card = fs::read_to_string(file).unwrap();
    assert!(card.contains("Ada Lovelace"));
    assert!(card.contains("ada@example.test"));
    assert!(card.contains("+44 20 7946 0958"));
}

// "help = \"Contacts whose name or email contains the text (ignoring case), or whose phone contains its digits (at least three): find <text>\"" — `crates/planning/contacts/manifest.toml`
#[test]
fn find_matches_names_and_emails_ignoring_case() {
    let (home, _) = setup();
    assert!(home
        .run(&["contacts", "add", "Ada Lovelace", "--email", "ada@example.test"])
        .ok());

    let by_name = home.run(&["contacts", "find", "ADA"]);
    assert!(by_name.stdout.contains("Ada Lovelace"));

    let by_email = home.run(&["contacts", "find", "EXAMPLE.TEST"]);
    assert!(by_email.stdout.contains("Ada Lovelace"));
}

// "help = \"Contacts whose name or email contains the text (ignoring case), or whose phone contains its digits (at least three): find <text>\"" — `crates/planning/contacts/manifest.toml`
#[test]
fn find_matches_phone_digits_and_requires_at_least_three() {
    let (home, _) = setup();
    assert!(home
        .run(&[
            "contacts",
            "add",
            "Phone Contact",
            "--phone",
            "+1 (212) 555-0100",
        ])
        .ok());

    let match_reply = home.run(&["contacts", "find", "555"]);
    assert!(match_reply.stdout.contains("Phone Contact"));

    let short_reply = home.run(&["contacts", "find", "55"]);
    assert!(!short_reply.stdout.contains("Phone Contact"));
}

// "Gives: names, emails, phone numbers." — `crates/planning/contacts/README.md`
#[test]
fn find_returns_two_matching_contacts() {
    let (home, _) = setup();
    assert!(home
        .run(&[
            "contacts",
            "add",
            "First Person",
            "--email",
            "first@shared.test",
        ])
        .ok());
    assert!(home
        .run(&[
            "contacts",
            "add",
            "Second Person",
            "--email",
            "second@shared.test",
        ])
        .ok());

    let reply = home.run(&["contacts", "find", "shared.test"]);
    assert!(reply.stdout.contains("First Person"));
    assert!(reply.stdout.contains("Second Person"));
}

// "Standard contact cards (vCard), in a local file." — `crates/planning/contacts/README.md`
#[test]
fn add_and_find_unicode_and_unusual_text() {
    let (home, _) = setup();
    let add = home.run(&[
        "contacts",
        "add",
        "Zoë O'Neil, Jr.",
        "--email",
        "zoe+odd_tag@example.test",
    ]);
    assert!(add.ok());

    let name_reply = home.run(&["contacts", "find", "Zoë"]);
    assert!(name_reply.stdout.contains("Zoë O'Neil"));

    let email_reply = home.run(&["contacts", "find", "odd_tag"]);
    assert!(email_reply.stdout.contains("Zoë O'Neil"));
}

// "Looks up, adds and changes contacts." — `crates/planning/contacts/README.md`
#[test]
fn find_on_an_empty_contact_file_has_no_match() {
    let (home, _) = setup();

    let reply = home.run(&["contacts", "find", "no-such-contact-9f31"]);
    assert!(!reply.stdout.contains("no-such-contact-9f31"));
}

// "help = \"Change a contact by UID; a given list replaces all old values: change <uid> [--name <name>] [--email <email>]... [--phone <phone>]...\"" — `crates/planning/contacts/manifest.toml`
#[test]
fn change_replaces_the_given_email_list() {
    let (home, file) = setup();
    let add = home.run(&[
        "contacts",
        "add",
        "Changeable Person",
        "--email",
        "old-one@example.test",
        "--email",
        "old-two@example.test",
    ]);
    assert!(add.ok());
    let uid = uid_from_reply(&add.json(), &file);

    let change = home.run(&[
        "contacts",
        "change",
        &uid,
        "--email",
        "new@example.test",
    ]);
    assert!(change.ok());

    let card = fs::read_to_string(file).unwrap();
    assert!(card.contains("new@example.test"));
    assert!(!card.contains("old-one@example.test"));
    assert!(!card.contains("old-two@example.test"));
    assert!(card.contains("Changeable Person"));
}

// "The terminal and GUI ask for Ava's yes only for `file-mover delete`, `notes delete`, `contacts delete` and `playback-log delete`." — `docs/rules.md`
#[test]
fn declining_delete_keeps_the_contact() {
    let (home, file) = setup();
    let add = home.run(&[
        "contacts",
        "add",
        "Keep Person",
        "--email",
        "keep@example.test",
    ]);
    assert!(add.ok());
    let uid = uid_from_reply(&add.json(), &file);

    let _reply = home.run_with_input(&["contacts", "delete", &uid], "n\n");

    let card = fs::read_to_string(file).unwrap();
    assert!(card.contains("Keep Person"));
    assert!(card.contains("keep@example.test"));
}

// "help = \"Delete one contact by UID (only when asked): delete <uid>\"" — `crates/planning/contacts/manifest.toml`
#[test]
fn confirming_delete_removes_the_contact() {
    let (home, file) = setup();
    let add = home.run(&[
        "contacts",
        "add",
        "Delete Person",
        "--email",
        "delete@example.test",
    ]);
    assert!(add.ok());
    let uid = uid_from_reply(&add.json(), &file);

    let reply = home.run_with_input(&["contacts", "delete", &uid], "y\n");
    assert!(reply.ok());

    let card = fs::read_to_string(file).unwrap_or_default();
    assert!(!card.contains("Delete Person"));
    assert!(!card.contains("delete@example.test"));
}
