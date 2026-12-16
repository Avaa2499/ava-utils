use std::fs;
use std::path::{Path, PathBuf};

use doc_tests::{Home, Reply};

fn s(path: &Path) -> &str {
    path.to_str().expect("test path must be UTF-8")
}

/// Checks the reply of a file-mover command that skipped every file it was given.
fn assert_all_skipped(reply: &Reply, skipped: &[(&Path, &str)]) {
    let mut expected = String::from("file-mover: all files were skipped\n");
    for (path, reason) in skipped {
        expected.push_str(&format!("Skipped {}: {reason}\n", path.display()));
    }
    assert_eq!(reply.code, 1, "stdout={} stderr={}", reply.stdout, reply.stderr);
    assert!(reply.stdout.is_empty(), "stdout must be empty: {}", reply.stdout);
    assert_eq!(reply.stderr, expected);
}

/// Returns the trash entry and its matching info file for one trashed file name.
fn trash_info(root: &Path, trashed: &Path) -> PathBuf {
    let name = trashed.file_name().expect("trash entry must have a name");
    let mut name = name.to_os_string();
    name.push(".trashinfo");
    root.join("info").join(name)
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn assert_file_bytes(path: &Path, expected: &[u8]) {
    let actual = fs::read(path)
        .unwrap_or_else(|err| panic!("cannot read {}: {err}", path.display()));
    assert!(
        actual.as_slice() == expected,
        "unexpected contents of {}: {:?} != {:?}",
        path.display(),
        actual,
        expected
    );
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("cannot read {}: {err}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect()
}

fn files_with_content(dir: &Path, content: &[u8]) -> Vec<PathBuf> {
    fn walk(dir: &Path, content: &[u8], found: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, content, found);
            } else if let Ok(bytes) = fs::read(&path) {
                if bytes.as_slice() == content {
                    found.push(path);
                }
            }
        }
    }

    let mut found = Vec::new();
    walk(dir, content, &mut found);
    found
}

fn configure_trash_root(home: &Home, folder_name: &str) -> PathBuf {
    let root = home.path().join(folder_name);
    fs::create_dir_all(root.join("files")).unwrap();
    fs::create_dir_all(root.join("info")).unwrap();

    let quoted_root = serde_json::to_string(s(&root)).unwrap();
    let config = format!("[file-mover]\ntrash_folder = {quoted_root}\n");
    fs::write(home.path().join("config.toml"), config).unwrap();
    root
}

fn trash_one_file(
    home: &Home,
    trash_root: &Path,
    file_name: &str,
    content: &[u8],
) -> (PathBuf, PathBuf) {
    let source = home.path().join("work").join(file_name);
    write_file(&source, content);

    let reply = home.run(&["file-mover", "trash", s(&source)]);
    assert!(
        reply.ok(),
        "trash failed: code={} stdout={} stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert!(!source.exists(), "trash must remove the original file");

    let found = files_with_content(&trash_root.join("files"), content);
    assert_eq!(
        found.len(),
        1,
        "expected exactly one trashed copy of {} in {}, found {:?}",
        file_name,
        trash_root.display(),
        found
    );
    (source, found[0].clone())
}

// "Copies, moves, trashes or deletes files." (crates/files/file-mover/README.md)
// "Copy files into a directory: copy [--keep-both] <directory> <file>..." (crates/files/file-mover/manifest.toml)
#[test]
fn copy_file_into_directory() {
    let home = Home::new();
    let dest = home.path().join("dest");
    fs::create_dir_all(&dest).unwrap();
    let source = home.path().join("work").join("notes.txt");
    write_file(&source, b"alpha");

    let reply = home.run(&["file-mover", "copy", s(&dest), s(&source)]);
    assert!(
        reply.ok(),
        "copy failed: code={} stdout={} stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );

    assert_file_bytes(&dest.join("notes.txt"), b"alpha");
    assert_file_bytes(&source, b"alpha");
}

// "Copy files into a directory: copy [--keep-both] <directory> <file>..." (crates/files/file-mover/manifest.toml)
#[test]
fn copy_multiple_files_including_empty_and_unicode() {
    let home = Home::new();
    let dest = home.path().join("dest");
    fs::create_dir_all(&dest).unwrap();

    let empty = home.path().join("work").join("empty file.txt");
    let unicode = home.path().join("work").join("café 東京.txt");
    write_file(&empty, b"");
    write_file(&unicode, "hello 🌍".as_bytes());

    let reply = home.run(&[
        "file-mover",
        "copy",
        s(&dest),
        s(&empty),
        s(&unicode),
    ]);
    assert!(
        reply.ok(),
        "multi-file copy failed: code={} stdout={} stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );

    assert_file_bytes(&dest.join("empty file.txt"), b"");
    assert_file_bytes(&dest.join("café 東京.txt"), "hello 🌍".as_bytes());
    assert!(empty.exists());
    assert!(unicode.exists());
}

// "By default, they skip an existing name." (crates/files/file-mover/README.md)
// "If every file is skipped, the terminal exits with code `1` and prints all skips to stderr." (crates/files/file-mover/README.md)
#[test]
fn copy_existing_destination_skips_by_default() {
    let home = Home::new();
    let dest = home.path().join("dest");
    fs::create_dir_all(&dest).unwrap();
    let existing = dest.join("report.txt");
    write_file(&existing, b"old report");

    let source = home.path().join("work").join("report.txt");
    write_file(&source, b"new report");

    let reply = home.run(&["file-mover", "copy", s(&dest), s(&source)]);
    assert_all_skipped(&reply, &[(&source, "destination already exists")]);

    assert_file_bytes(&existing, b"old report");
    assert_file_bytes(&source, b"new report");
    assert_eq!(entries(&dest).len(), 1);
}

// "If a destination already exists, it skips the file or keeps both." (crates/files/file-mover/README.md)
#[test]
fn copy_keep_both_keeps_existing_and_new_file() {
    let home = Home::new();
    let dest = home.path().join("dest");
    fs::create_dir_all(&dest).unwrap();
    let existing = dest.join("report.txt");
    write_file(&existing, b"old version");

    let source = home.path().join("work").join("report.txt");
    write_file(&source, b"new version");

    let reply = home.run(&[
        "file-mover",
        "copy",
        "--keep-both",
        s(&dest),
        s(&source),
    ]);
    assert!(
        reply.ok(),
        "copy --keep-both failed: code={} stdout={} stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );

    assert_file_bytes(&existing, b"old version");
    assert_file_bytes(&source, b"new version");
    assert_eq!(entries(&dest).len(), 2);
    assert_eq!(files_with_content(&dest, b"new version").len(), 1);
}

// "Copies, moves, trashes or deletes files." (crates/files/file-mover/README.md)
// "Move files into a directory: move [--keep-both] <directory> <file>..." (crates/files/file-mover/manifest.toml)
#[test]
fn move_file_into_directory() {
    let home = Home::new();
    let dest = home.path().join("dest");
    fs::create_dir_all(&dest).unwrap();
    let source = home.path().join("work").join("archive.bin");
    write_file(&source, b"move me");

    let reply = home.run(&["file-mover", "move", s(&dest), s(&source)]);
    assert!(
        reply.ok(),
        "move failed: code={} stdout={} stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );

    assert!(!source.exists());
    assert_file_bytes(&dest.join("archive.bin"), b"move me");
}

// "By default, they skip an existing name." (crates/files/file-mover/README.md)
// "If every file is skipped, the terminal exits with code `1` and prints all skips to stderr." (crates/files/file-mover/README.md)
#[test]
fn move_existing_destination_skips_and_keeps_source() {
    let home = Home::new();
    let dest = home.path().join("dest");
    fs::create_dir_all(&dest).unwrap();
    let existing = dest.join("archive.bin");
    write_file(&existing, b"old archive");

    let source = home.path().join("work").join("archive.bin");
    write_file(&source, b"new archive");

    let reply = home.run(&["file-mover", "move", s(&dest), s(&source)]);
    assert_all_skipped(&reply, &[(&source, "destination already exists")]);

    assert_file_bytes(&existing, b"old archive");
    assert_file_bytes(&source, b"new archive");
    assert_eq!(entries(&dest).len(), 1);
}

// "If a destination already exists, it skips the file or keeps both." (crates/files/file-mover/README.md)
#[test]
fn move_keep_both_keeps_existing_and_new_file() {
    let home = Home::new();
    let dest = home.path().join("dest");
    fs::create_dir_all(&dest).unwrap();
    let existing = dest.join("archive.bin");
    write_file(&existing, b"old archive");

    let source = home.path().join("work").join("archive.bin");
    write_file(&source, b"new archive");

    let reply = home.run(&[
        "file-mover",
        "move",
        "--keep-both",
        s(&dest),
        s(&source),
    ]);
    assert!(
        reply.ok(),
        "move --keep-both failed: code={} stdout={} stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );

    assert_file_bytes(&existing, b"old archive");
    assert!(!source.exists());
    assert_eq!(entries(&dest).len(), 2);
    assert_eq!(files_with_content(&dest, b"new archive").len(), 1);
}

// "Send files to the trash: trash <file>..." (crates/files/file-mover/manifest.toml)
// "Home trash root (auto uses XDG_DATA_HOME or HOME), or an absolute path to a trash root with files and info folders" (crates/files/file-mover/manifest.toml)
#[test]
fn trash_sends_file_to_configured_trash_root() {
    let home = Home::new();
    let root = configure_trash_root(&home, "custom-trash");
    let source = home.path().join("work").join("photo.raw");
    write_file(&source, b"raw bytes");

    let reply = home.run(&["file-mover", "trash", s(&source)]);
    assert!(
        reply.ok(),
        "trash failed: code={} stdout={} stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );

    assert!(!source.exists());
    let in_trash = files_with_content(&root.join("files"), b"raw bytes");
    assert_eq!(
        in_trash.len(),
        1,
        "expected one trashed copy under {}, found {:?}",
        root.join("files").display(),
        in_trash
    );
}

// "Send files to the trash: trash <file>..." (crates/files/file-mover/manifest.toml)
#[test]
fn trash_multiple_files_with_odd_and_unicode_names() {
    let home = Home::new();
    let root = configure_trash_root(&home, "custom-trash");
    let dir = home.path().join("work");

    let first = dir.join("sp ace — ünïcode 東京.txt");
    let second = dir.join("quote'and;semi [draft].txt");
    write_file(&first, b"first unique payload");
    write_file(&second, b"second unique payload");

    let reply = home.run(&["file-mover", "trash", s(&first), s(&second)]);
    assert!(
        reply.ok(),
        "multi-file trash failed: code={} stdout={} stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );

    assert!(!first.exists());
    assert!(!second.exists());
    assert_eq!(
        files_with_content(&root.join("files"), b"first unique payload").len(),
        1
    );
    assert_eq!(
        files_with_content(&root.join("files"), b"second unique payload").len(),
        1
    );
}

// "Trash before delete." (crates/files/file-mover/README.md)
// "`delete --confirm` also needs a yes in a terminal or in the GUI." (crates/files/file-mover/README.md)
// "Permanently delete selected trash files after user approval: delete --confirm <file>..." (crates/files/file-mover/manifest.toml)
#[test]
fn delete_without_yes_leaves_trashed_file_alone() {
    let home = Home::new();
    let root = configure_trash_root(&home, "custom-trash");
    let (_source, trashed) = trash_one_file(&home, &root, "doomed.txt", b"keep without yes");

    let reply = home.run_with_input(
        &["file-mover", "delete", "--confirm", s(&trashed)],
        "n\n",
    );
    assert!(
        trashed.exists(),
        "file must remain when confirmation is refused: code={} stdout={} stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
}

// "Trash before delete." (crates/files/file-mover/README.md)
// "`delete --confirm <file>...` needs approval in a terminal or the GUI. Give the entry under `<trash>/files/`. It needs a matching regular file at `<trash>/info/<name>.trashinfo`. Delete removes both." (crates/files/file-mover/README.md)
// "Permanently delete entries in the trash files/ folder and their matching info files after user approval: delete --confirm <trash-file>..." (crates/files/file-mover/manifest.toml)
#[test]
fn delete_with_yes_permanently_removes_trashed_file() {
    let home = Home::new();
    let root = configure_trash_root(&home, "custom-trash");
    let (_source, trashed) = trash_one_file(&home, &root, "doomed.txt", b"delete with yes");
    let info = trash_info(&root, &trashed);
    assert!(info.is_file(), "setup: the trash info file must exist");

    let reply = home.run_with_terminal(
        &["file-mover", "delete", "--confirm", s(&trashed)],
        "y",
    );
    assert!(
        reply.ok(),
        "confirmed delete failed: code={} stdout={} stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert!(
        reply.stdout.contains("\"Delete\"") && reply.stdout.contains(s(&trashed)),
        "the reply must report the deleted trash entry: {}",
        reply.stdout
    );
    assert!(
        !trashed.exists(),
        "confirmed delete must permanently remove the trashed file"
    );
    assert!(
        !info.exists(),
        "confirmed delete must remove the matching trash info file"
    );
}

// "Errors are sent back as messages and never crash the crate." (docs/architecture.md)
// "Missing sources, bad destination directories, conflicts and other per-file errors list the path and reason. If every file is skipped, the terminal exits with code `1` and prints all skips to stderr." (crates/files/file-mover/README.md)
#[test]
fn missing_source_commands_fail_without_side_effects() {
    let home = Home::new();
    let dest = home.path().join("dest");
    fs::create_dir_all(&dest).unwrap();
    let missing = home.path().join("work").join("not-there.txt");
    let reason = "No such file or directory (os error 2)";

    let copy = home.run(&["file-mover", "copy", s(&dest), s(&missing)]);
    assert_all_skipped(&copy, &[(&missing, reason)]);
    assert!(entries(&dest).is_empty());

    let moved = home.run(&["file-mover", "move", s(&dest), s(&missing)]);
    assert_all_skipped(&moved, &[(&missing, reason)]);
    assert!(entries(&dest).is_empty());

    let trashed = home.run(&["file-mover", "trash", s(&missing)]);
    assert_all_skipped(&trashed, &[(&missing, reason)]);
    assert!(!missing.exists());
}
