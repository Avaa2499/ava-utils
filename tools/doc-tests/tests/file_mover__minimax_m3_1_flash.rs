use doc_tests::{Home, Reply};
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Checks the reply of a file-mover command that skipped every file it was given.
fn assert_all_skipped(reply: &Reply, skipped: &[(&Path, &str)]) {
    let mut expected = String::from("file-mover: all files were skipped\n");
    for (path, reason) in skipped {
        expected.push_str(&format!("Skipped {}: {reason}\n", path.display()));
    }
    assert_eq!(reply.code, 1, "stdout={} stderr={}", reply.stdout, reply.stderr);
    assert!(
        reply.stdout.is_empty(),
        "stdout must be empty: {}",
        reply.stdout
    );
    assert_eq!(reply.stderr, expected);
}

/// The trash entry holding the given bytes, and its matching info file.
fn trash_entry(root: &Path, contents: &[u8]) -> (PathBuf, PathBuf) {
    let entries = files_with_content(&root.join("files"), contents);
    assert_eq!(
        entries.len(),
        1,
        "setup: expected one trash entry holding {contents:?}, found {entries:?}"
    );
    let mut name = entries[0].file_name().unwrap().to_os_string();
    name.push(".trashinfo");
    let info = root.join("info").join(name);
    assert!(info.is_file(), "setup: {} must exist", info.display());
    (entries[0].clone(), info)
}

fn create_dir(path: &Path) {
    fs::create_dir_all(path).unwrap();
}

fn write_file(path: &Path, contents: &[u8]) {
    fs::write(path, contents).unwrap();
}

fn path_arg(path: &Path) -> String {
    path.to_str()
        .expect("test paths must be valid UTF-8")
        .to_owned()
}

fn collect_regular_files(dir: &Path, files: &mut Vec<PathBuf>, skip_logs: bool) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    for entry in entries {
        let entry = entry.unwrap();
        let file_type = entry.file_type().unwrap();

        if file_type.is_dir() {
            let name = entry.file_name();
            if skip_logs && name.as_os_str() == OsStr::new("logs") {
                continue;
            }
            collect_regular_files(&entry.path(), files, skip_logs);
        } else if file_type.is_file() {
            files.push(entry.path());
        }
    }
}

fn regular_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_regular_files(root, &mut files, false);
    files
}

fn record_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_regular_files(root, &mut files, true);
    files
}

fn files_with_content(root: &Path, expected: &[u8]) -> Vec<PathBuf> {
    regular_files(root)
        .into_iter()
        .filter(|path| {
            fs::read(path)
                .map(|contents| contents == expected)
                .unwrap_or(false)
        })
        .collect()
}

fn contains_bytes(data: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > data.len() {
        return false;
    }

    data.windows(needle.len()).any(|window| window == needle)
}

fn has_record(root: &Path, source: &Path, destination: &Path) -> bool {
    let source = source.to_string_lossy();
    let destination = destination.to_string_lossy();

    record_files(root).into_iter().any(|path| {
        let Ok(data) = fs::read(path) else {
            return false;
        };

        contains_bytes(&data, source.as_bytes())
            && contains_bytes(&data, destination.as_bytes())
    })
}

fn configure_trash(home: &Home, root: &Path) {
    let escaped = root
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");

    fs::write(
        home.path().join("config.toml"),
        format!("[file-mover]\ntrash_folder = \"{escaped}\"\n"),
    )
    .unwrap();
}

fn configured_trash(home: &Home) -> PathBuf {
    let root = home.path().join("trash-root");
    create_dir(&root.join("files"));
    create_dir(&root.join("info"));

    let root = fs::canonicalize(root).unwrap();
    configure_trash(home, &root);
    root
}

// crates/files/file-mover/README.md: "Copies, moves, trashes or deletes files."
// crates/files/file-mover/README.md: "It keeps a record of what it did (what, from where, to where, when), so anything can be undone and storage-report can show what was freed."
#[test]
fn copy_copies_contents_and_records_the_operation() {
    let home = Home::new();
    let input = home.path().join("input");
    let destination = home.path().join("output");
    create_dir(&input);
    create_dir(&destination);

    let source = input.join("report.txt");
    write_file(&source, b"copy payload");

    let source = fs::canonicalize(source).unwrap();
    let destination = fs::canonicalize(destination).unwrap();
    let source_arg = path_arg(&source);
    let destination_arg = path_arg(&destination);

    let reply = home.run(&[
        "file-mover",
        "copy",
        destination_arg.as_str(),
        source_arg.as_str(),
    ]);

    assert!(
        reply.ok(),
        "copy failed: code={}, stdout={}, stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert_eq!(fs::read(&source).unwrap(), b"copy payload");

    let copied = files_with_content(&destination, b"copy payload");
    assert_eq!(copied.len(), 1, "unexpected copied files: {copied:?}");

    assert!(
        has_record(
            &home.path().join("file-mover"),
            &source,
            &destination
        ),
        "no on-disk record contained both source {source:?} and destination {destination:?}"
    );
}

// crates/files/file-mover/README.md: "A failed copy never loses the file."
// crates/files/file-mover/README.md: "It copies and verifies the file before removing the source, so it can work across filesystems. `move` also verifies a copy before removing its source."
#[test]
fn move_keeps_the_source_when_copying_fails() {
    let home = Home::new();
    let input = home.path().join("input");
    create_dir(&input);

    let source = input.join("document.txt");
    write_file(&source, b"move payload");
    let source = fs::canonicalize(source).unwrap();
    let source_arg = path_arg(&source);

    // A destination that is not a directory is refused while the job is planned.
    let blocked_destination = home.path().join("destination-is-a-file");
    write_file(&blocked_destination, b"not a directory");
    let blocked_destination = fs::canonicalize(blocked_destination).unwrap();

    let planned = home.run(&[
        "file-mover",
        "move",
        path_arg(&blocked_destination).as_str(),
        source_arg.as_str(),
    ]);

    assert_all_skipped(
        &planned,
        &[(&source, "destination must be a directory")],
    );
    assert!(source.exists(), "a refused move removed its source");
    assert_eq!(
        fs::read(&blocked_destination).unwrap(),
        b"not a directory",
        "a refused move changed the destination"
    );

    // A destination nobody can write to passes planning. The copy then fails.
    let destination = home.path().join("output");
    create_dir(&destination);
    fs::set_permissions(&destination, fs::Permissions::from_mode(0o555)).unwrap();
    let destination = fs::canonicalize(destination).unwrap();
    let destination_arg = path_arg(&destination);

    let failed = home.run(&[
        "file-mover",
        "move",
        destination_arg.as_str(),
        source_arg.as_str(),
    ]);

    assert_all_skipped(&failed, &[(&source, "Permission denied (os error 13)")]);
    assert!(source.exists(), "a failed move removed its source");
    assert_eq!(fs::read(&source).unwrap(), b"move payload");
    assert!(
        regular_files(&destination).is_empty(),
        "a failed move left a partial copy behind"
    );

    fs::set_permissions(&destination, fs::Permissions::from_mode(0o755)).unwrap();
    let reply = home.run(&[
        "file-mover",
        "move",
        destination_arg.as_str(),
        source_arg.as_str(),
    ]);

    assert!(reply.ok(), "valid move failed");
    assert!(!source.exists(), "successful move left its source behind");

    let moved = files_with_content(&destination, b"move payload");
    assert_eq!(moved.len(), 1, "unexpected moved files: {moved:?}");
}

// crates/files/file-mover/README.md: "By default, they skip an existing name."
// crates/files/file-mover/README.md: "If every file is skipped, the terminal exits with code `1` and prints all skips to stderr."
#[test]
fn copy_skips_an_existing_destination_by_default() {
    let home = Home::new();
    let input = home.path().join("input");
    let destination = home.path().join("output");
    create_dir(&input);
    create_dir(&destination);

    let existing = destination.join("same-name.txt");
    write_file(&existing, b"existing contents");

    let source = input.join("same-name.txt");
    write_file(&source, b"new contents");

    let source = fs::canonicalize(source).unwrap();
    let destination = fs::canonicalize(destination).unwrap();
    let source_arg = path_arg(&source);
    let destination_arg = path_arg(&destination);

    let reply = home.run(&[
        "file-mover",
        "copy",
        destination_arg.as_str(),
        source_arg.as_str(),
    ]);

    assert_all_skipped(&reply, &[(&source, "destination already exists")]);
    assert!(source.exists(), "copy removed its source");
    assert_eq!(fs::read(&existing).unwrap(), b"existing contents");
    assert!(
        files_with_content(&destination, b"new contents").is_empty(),
        "the conflicting destination was overwritten or duplicated"
    );
    assert_eq!(regular_files(&destination).len(), 1);
}

// crates/files/file-mover/README.md: "If a destination already exists, it skips the file or keeps both."
#[test]
fn copy_keep_both_preserves_the_existing_destination() {
    let home = Home::new();
    let input = home.path().join("input");
    let destination = home.path().join("output");
    create_dir(&input);
    create_dir(&destination);

    let existing = destination.join("same-name.txt");
    write_file(&existing, b"existing contents");

    let source = input.join("same-name.txt");
    write_file(&source, b"new contents");

    let source = fs::canonicalize(source).unwrap();
    let destination = fs::canonicalize(destination).unwrap();
    let source_arg = path_arg(&source);
    let destination_arg = path_arg(&destination);

    let reply = home.run(&[
        "file-mover",
        "copy",
        "--keep-both",
        destination_arg.as_str(),
        source_arg.as_str(),
    ]);

    assert!(
        reply.ok(),
        "copy failed: code={}, stdout={}, stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert!(source.exists(), "copy removed its source");
    assert_eq!(fs::read(&existing).unwrap(), b"existing contents");

    let files = regular_files(&destination);
    assert_eq!(files.len(), 2, "keep-both did not retain two files: {files:?}");
    assert_eq!(
        files_with_content(&destination, b"new contents").len(),
        1,
        "the new contents were not retained exactly once"
    );
}

// crates/files/file-mover/manifest.toml: "Send files to the trash: trash <file>..."
// crates/files/file-mover/README.md: "Copies, moves, trashes or deletes files."
#[test]
fn trash_removes_the_source_and_stores_the_file() {
    let home = Home::new();
    let trash_root = configured_trash(&home);
    let input = home.path().join("input");
    create_dir(&input);

    let source = input.join("discarded.txt");
    write_file(&source, b"trash payload");
    let source = fs::canonicalize(source).unwrap();
    let source_arg = path_arg(&source);

    let reply = home.run(&["file-mover", "trash", source_arg.as_str()]);

    assert!(
        reply.ok(),
        "trash failed: code={}, stdout={}, stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert!(!source.exists(), "trash left the source in place");

    let trashed = files_with_content(&trash_root, b"trash payload");
    assert_eq!(trashed.len(), 1, "unexpected trashed files: {trashed:?}");
}

// crates/files/file-mover/README.md: "`delete --confirm` also needs a yes in a terminal or in the GUI."
#[test]
fn permanent_delete_without_confirmation_keeps_the_trashed_file() {
    let home = Home::new();
    let trash_root = configured_trash(&home);
    let input = home.path().join("input");
    create_dir(&input);

    let source = input.join("keep-until-approved.txt");
    write_file(&source, b"protected payload");
    let source = fs::canonicalize(source).unwrap();
    let source_arg = path_arg(&source);

    let trashed = home.run(&["file-mover", "trash", source_arg.as_str()]);
    assert!(
        trashed.ok(),
        "trash failed: code={}, stdout={}, stderr={}",
        trashed.code,
        trashed.stdout,
        trashed.stderr
    );

    let payloads = files_with_content(&trash_root, b"protected payload");
    assert_eq!(payloads.len(), 1);
    let payload = &payloads[0];
    let payload_arg = path_arg(payload);

    let reply = home.run(&[
        "file-mover",
        "delete",
        "--confirm",
        payload_arg.as_str(),
    ]);

    assert!(!reply.ok(), "permanent delete succeeded without confirmation");
    assert!(payload.exists(), "unconfirmed permanent delete removed the file");
}

// crates/files/file-mover/README.md: "Trash before delete."
// crates/files/file-mover/README.md: "`delete --confirm <file>...` needs approval in a terminal or the GUI. Give the entry under `<trash>/files/`. It needs a matching regular file at `<trash>/info/<name>.trashinfo`. Delete removes both. It skips ordinary paths outside the trash."
// crates/files/file-mover/manifest.toml: "Permanently delete entries in the trash files/ folder and their matching info files after user approval: delete --confirm <trash-file>..."
#[test]
fn confirmed_permanent_delete_removes_only_trashed_files() {
    let home = Home::new();
    let trash_root = configured_trash(&home);
    let input = home.path().join("input");
    create_dir(&input);

    let ordinary = input.join("ordinary.txt");
    write_file(&ordinary, b"not in trash");
    let ordinary = fs::canonicalize(ordinary).unwrap();

    let ordinary_reply = home.run_with_terminal(
        &["file-mover", "delete", "--confirm", path_arg(&ordinary).as_str()],
        "y",
    );
    // The prompt goes to stdout, so stdout holds the prompt and no JSON reply.
    assert_eq!(ordinary_reply.code, 1, "{}", ordinary_reply.stderr);
    assert!(
        ordinary_reply.stdout.ends_with("Run? [y/N] "),
        "stdout must hold only the prompt: {}",
        ordinary_reply.stdout
    );
    assert_eq!(
        ordinary_reply.stderr,
        format!(
            "file-mover: all files were skipped\nSkipped {}: permanent deletion requires a file in the configured trash\n",
            ordinary.display()
        )
    );
    assert_eq!(
        fs::read(&ordinary).unwrap(),
        b"not in trash",
        "a file outside the trash was permanently deleted"
    );

    let source = input.join("approved.txt");
    write_file(&source, b"approved payload");
    let source = fs::canonicalize(source).unwrap();

    let trashed = home.run(&["file-mover", "trash", path_arg(&source).as_str()]);
    assert!(
        trashed.ok(),
        "trash failed: code={}, stdout={}, stderr={}",
        trashed.code,
        trashed.stdout,
        trashed.stderr
    );
    let (payload, info) = trash_entry(&trash_root, b"approved payload");

    let reply = home.run_with_terminal(
        &[
            "file-mover",
            "delete",
            "--confirm",
            path_arg(&payload).as_str(),
        ],
        "y",
    );

    assert!(
        reply.ok(),
        "confirmed permanent delete failed: code={}, stdout={}, stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert!(
        reply.stdout.contains("\"Delete\"") && reply.stdout.contains(path_arg(&payload).as_str()),
        "the reply must report the deleted trash entry: {}",
        reply.stdout
    );
    assert!(
        !payload.exists(),
        "confirmed permanent delete left the file"
    );
    assert!(
        !info.exists(),
        "confirmed permanent delete left the trash info file"
    );
}

// crates/files/file-mover/manifest.toml: "Copy files into a directory: copy [--keep-both] <directory> <file>..."
// crates/files/file-mover/README.md: "Copies, moves, trashes or deletes files."
#[test]
fn copy_handles_an_empty_file() {
    let home = Home::new();
    let input = home.path().join("input");
    let destination = home.path().join("output");
    create_dir(&input);
    create_dir(&destination);

    let source = input.join("empty.txt");
    write_file(&source, b"");

    let source = fs::canonicalize(source).unwrap();
    let destination = fs::canonicalize(destination).unwrap();
    let source_arg = path_arg(&source);
    let destination_arg = path_arg(&destination);

    let reply = home.run(&[
        "file-mover",
        "copy",
        destination_arg.as_str(),
        source_arg.as_str(),
    ]);

    assert!(
        reply.ok(),
        "copy failed: code={}, stdout={}, stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert!(source.exists());
    assert_eq!(fs::metadata(&source).unwrap().len(), 0);

    let copied = regular_files(&destination);
    assert_eq!(copied.len(), 1, "unexpected copied files: {copied:?}");
    assert_eq!(fs::read(&copied[0]).unwrap().len(), 0);
}

// crates/files/file-mover/manifest.toml: "Copy files into a directory: copy [--keep-both] <directory> <file>..."
// crates/files/file-mover/README.md: "Copies, moves, trashes or deletes files."
#[test]
fn copy_handles_odd_characters_and_unicode_in_file_names() {
    let home = Home::new();
    let input = home.path().join("input");
    let destination = home.path().join("output");
    create_dir(&input);
    create_dir(&destination);

    let source = input.join("odd ; & | $ 'name' — ünïcodé 😀.txt");
    write_file(&source, b"unicode payload");

    let source = fs::canonicalize(source).unwrap();
    let destination = fs::canonicalize(destination).unwrap();
    let source_arg = path_arg(&source);
    let destination_arg = path_arg(&destination);

    let reply = home.run(&[
        "file-mover",
        "copy",
        destination_arg.as_str(),
        source_arg.as_str(),
    ]);

    assert!(
        reply.ok(),
        "copy failed: code={}, stdout={}, stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert!(source.exists());

    let copied = regular_files(&destination);
    assert_eq!(copied.len(), 1, "unexpected copied files: {copied:?}");
    assert_eq!(fs::read(&copied[0]).unwrap(), b"unicode payload");
}

// docs/architecture.md: "Exit code `2` means bad arguments or an unknown crate. Exit code `1` means a crate or runtime error, or no approval. An all-skipped file-mover job reports each path and reason as a crate error."
// crates/files/file-mover/README.md: "Missing sources, bad destination directories, conflicts and other per-file errors list the path and reason. If every file is skipped, the terminal exits with code `1` and prints all skips to stderr."
// crates/files/file-mover/manifest.toml: "Copy files into a directory: copy [--keep-both] <directory> <file>..."
#[test]
fn copy_with_no_file_or_a_missing_file_is_an_error() {
    let home = Home::new();
    let input = home.path().join("input");
    let destination = home.path().join("output");
    create_dir(&input);
    create_dir(&destination);

    let destination = fs::canonicalize(destination).unwrap();

    let no_files = home.run(&["file-mover", "copy", path_arg(&destination).as_str()]);
    assert_eq!(
        no_files.code, 2,
        "copy without a file is a bad argument: {} {}",
        no_files.stdout, no_files.stderr
    );
    assert!(
        no_files.stdout.is_empty() && no_files.stderr.contains("select at least one file"),
        "the argument error must reach the user: {} {}",
        no_files.stdout,
        no_files.stderr
    );

    let missing = input.join("missing.txt");
    let missing_file = home.run(&[
        "file-mover",
        "copy",
        path_arg(&destination).as_str(),
        path_arg(&missing).as_str(),
    ]);

    assert_all_skipped(
        &missing_file,
        &[(&missing, "No such file or directory (os error 2)")],
    );
    assert!(regular_files(&destination).is_empty());
}

// crates/files/file-mover/manifest.toml: "Copy files into a directory: copy [--keep-both] <directory> <file>..."
// crates/files/file-mover/README.md: "If a destination already exists, it skips the file or keeps both."
#[test]
fn duplicate_source_in_one_copy_does_not_create_a_duplicate() {
    let home = Home::new();
    let input = home.path().join("input");
    let destination = home.path().join("output");
    create_dir(&input);
    create_dir(&destination);

    let source = input.join("once.txt");
    write_file(&source, b"duplicate payload");

    let source = fs::canonicalize(source).unwrap();
    let destination = fs::canonicalize(destination).unwrap();
    let source_arg = path_arg(&source);
    let destination_arg = path_arg(&destination);

    let reply = home.run(&[
        "file-mover",
        "copy",
        destination_arg.as_str(),
        source_arg.as_str(),
        source_arg.as_str(),
    ]);

    assert!(
        reply.ok(),
        "copy failed: code={}, stdout={}, stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert!(source.exists(), "copy removed its source");

    let copied = files_with_content(&destination, b"duplicate payload");
    assert_eq!(copied.len(), 1, "duplicate input was copied more than once");
    assert_eq!(regular_files(&destination).len(), 1);
}

// crates/files/file-mover/manifest.toml: "Move files into a directory: move [--keep-both] <directory> <file>..."
// crates/files/file-mover/README.md: "Copies, moves, trashes or deletes files."
#[test]
fn move_handles_two_files_at_once() {
    let home = Home::new();
    let input = home.path().join("input");
    let destination = home.path().join("output");
    create_dir(&input);
    create_dir(&destination);

    let first = input.join("first.txt");
    let second = input.join("second.txt");
    write_file(&first, b"first payload");
    write_file(&second, b"second payload");

    let first = fs::canonicalize(first).unwrap();
    let second = fs::canonicalize(second).unwrap();
    let destination = fs::canonicalize(destination).unwrap();
    let first_arg = path_arg(&first);
    let second_arg = path_arg(&second);
    let destination_arg = path_arg(&destination);

    let reply = home.run(&[
        "file-mover",
        "move",
        destination_arg.as_str(),
        first_arg.as_str(),
        second_arg.as_str(),
    ]);

    assert!(
        reply.ok(),
        "move failed: code={}, stdout={}, stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert!(!first.exists(), "first source was not moved");
    assert!(!second.exists(), "second source was not moved");
    assert_eq!(regular_files(&destination).len(), 2);
    assert_eq!(files_with_content(&destination, b"first payload").len(), 1);
    assert_eq!(files_with_content(&destination, b"second payload").len(), 1);
}
