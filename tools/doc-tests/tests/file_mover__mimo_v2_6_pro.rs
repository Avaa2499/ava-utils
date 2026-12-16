use doc_tests::{Home, Reply};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn write_file(path: &Path, contents: &str) {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(path, contents).unwrap();
}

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
    let entry = find_with_content(&root.join("files"), contents)
        .unwrap_or_else(|| panic!("setup: no trash entry holding {contents:?}"));
    let mut name = entry.file_name().unwrap().to_os_string();
    name.push(".trashinfo");
    let info = root.join("info").join(name);
    assert!(info.is_file(), "setup: {} must exist", info.display());
    (entry, info)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn abs(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|e| panic!("cannot resolve {}: {e}", path.display()))
}

fn s(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn find_with_content(dir: &Path, needle: &[u8]) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if fs::read(&path).map(|b| b.as_slice() == needle).unwrap_or(false) {
                return Some(path);
            }
        }
    }
    None
}

fn find_naming(dir: &Path, needle: &[u8], skip_logs: bool) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if skip_logs && path.components().any(|c| c.as_os_str() == "logs") {
                continue;
            }
            let hit = fs::read(&path)
                .map(|hay| hay.windows(needle.len()).any(|w| w == needle))
                .unwrap_or(false);
            if hit {
                return Some(path);
            }
        }
    }
    None
}

fn count_files(dir: &Path) -> usize {
    fs::read_dir(dir)
        .map(|rd| rd.flatten().filter(|e| e.path().is_file()).count())
        .unwrap_or(0)
}

fn set_trash_root(home: &Home) -> PathBuf {
    let root = home.path().join("trash-root");
    fs::create_dir_all(root.join("files")).unwrap();
    fs::create_dir_all(root.join("info")).unwrap();
    let root = abs(&root);
    let escaped = root
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    write_file(
        &home.path().join("config.toml"),
        &format!("[file-mover]\ntrash_folder = \"{escaped}\"\n"),
    );
    root
}

// crates/files/file-mover/manifest.toml: "Copy files into a directory: copy [--keep-both] <directory> <file>..."
#[test]
fn copy_one_file_into_a_directory() {
    let home = Home::new();
    let base = home.path().join("copy-one");
    let dest = base.join("dest");
    fs::create_dir_all(&dest).unwrap();
    let src = base.join("src.txt");
    write_file(&src, "copy me\n");
    let (dest, src) = (abs(&dest), abs(&src));

    let reply = home.run(&["file-mover", "copy", s(&dest), s(&src)]);

    assert!(
        reply.ok(),
        "copy must succeed, exit code {}: {} {}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert_eq!(
        fs::read_to_string(dest.join("src.txt")).unwrap(),
        "copy me\n",
        "the copy must hold the same bytes"
    );
    assert!(src.exists(), "a copy must leave the source where it is");
}

// crates/files/file-mover/manifest.toml: "Move files into a directory: move [--keep-both] <directory> <file>..."
#[test]
fn move_one_file_into_a_directory() {
    let home = Home::new();
    let base = home.path().join("move-one");
    let dest = base.join("dest");
    fs::create_dir_all(&dest).unwrap();
    let src = base.join("src.txt");
    write_file(&src, "move me\n");
    let (dest, src) = (abs(&dest), abs(&src));

    let reply = home.run(&["file-mover", "move", s(&dest), s(&src)]);

    assert!(
        reply.ok(),
        "move must succeed, exit code {}: {} {}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert_eq!(
        fs::read_to_string(dest.join("src.txt")).unwrap(),
        "move me\n",
        "the moved file must hold the same bytes"
    );
    assert!(!src.exists(), "a move must take the source away");
}

// crates/files/file-mover/manifest.toml: "Copy files into a directory: copy [--keep-both] <directory> <file>..."
#[test]
fn copy_two_files_at_once() {
    let home = Home::new();
    let base = home.path().join("copy-two");
    let dest = base.join("dest");
    fs::create_dir_all(&dest).unwrap();
    let one = base.join("one.txt");
    let two = base.join("two.txt");
    write_file(&one, "first\n");
    write_file(&two, "second\n");
    let (dest, one, two) = (abs(&dest), abs(&one), abs(&two));

    let reply = home.run(&["file-mover", "copy", s(&dest), s(&one), s(&two)]);

    assert!(
        reply.ok(),
        "copying two files in one job must succeed, exit code {}: {} {}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert_eq!(fs::read_to_string(dest.join("one.txt")).unwrap(), "first\n");
    assert_eq!(fs::read_to_string(dest.join("two.txt")).unwrap(), "second\n");
}

// crates/files/file-mover/README.md: "Copies, moves, trashes or deletes files."
#[test]
fn copy_empty_file_and_odd_unicode_names() {
    let home = Home::new();
    let base = home.path().join("odd-names");
    let dest = base.join("dest");
    fs::create_dir_all(&dest).unwrap();
    let empty = base.join("empty.txt");
    write_file(&empty, "");
    let odd_name = "héllo wörld 'quo\"te' & ;brackets [x] 🚀.txt";
    let odd = base.join(odd_name);
    write_file(&odd, "odd bytes ✓\n");
    let (dest, empty, odd) = (abs(&dest), abs(&empty), abs(&odd));

    let reply = home.run(&["file-mover", "copy", s(&dest), s(&empty), s(&odd)]);

    assert!(
        reply.ok(),
        "copy must handle an empty file and an odd unicode name, exit code {}: {} {}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert_eq!(
        fs::metadata(dest.join("empty.txt")).unwrap().len(),
        0,
        "an empty file must stay empty"
    );
    let copied = dest.join(odd.file_name().unwrap());
    assert_eq!(
        fs::read_to_string(&copied).unwrap(),
        "odd bytes ✓\n",
        "an odd unicode name must survive the copy unchanged"
    );
}

// crates/files/file-mover/README.md: "If a destination already exists, it skips the file or keeps both."
#[test]
fn move_skips_a_file_that_already_exists() {
    let home = Home::new();
    let base = home.path().join("skip-move");
    let dest = base.join("dest");
    fs::create_dir_all(&dest).unwrap();
    write_file(&dest.join("skipme.txt"), "destination version\n");
    let src = base.join("skipme.txt");
    write_file(&src, "source version\n");
    let (dest, src) = (abs(&dest), abs(&src));

    let reply = home.run(&["file-mover", "move", s(&dest), s(&src)]);

    assert_eq!(
        fs::read_to_string(dest.join("skipme.txt")).unwrap(),
        "destination version\n",
        "the file already in the destination must not be touched: {} {}",
        reply.stdout,
        reply.stderr
    );
    assert_eq!(
        fs::read_to_string(&src).unwrap(),
        "source version\n",
        "a skipped move must leave the source in place: {} {}",
        reply.stdout,
        reply.stderr
    );
    assert_eq!(
        count_files(&dest),
        1,
        "a skipped file must not add anything to the destination: {} {}",
        reply.stdout,
        reply.stderr
    );
}

// crates/files/file-mover/README.md: "If a destination already exists, it skips the file or keeps both."
#[test]
fn copy_keep_both_keeps_both_files() {
    let home = Home::new();
    let base = home.path().join("keep-both");
    let dest = base.join("dest");
    fs::create_dir_all(&dest).unwrap();
    write_file(&dest.join("both.txt"), "destination version\n");
    let src = base.join("both.txt");
    write_file(&src, "source version\n");
    let (dest, src) = (abs(&dest), abs(&src));

    let reply = home.run(&["file-mover", "copy", "--keep-both", s(&dest), s(&src)]);

    assert!(
        reply.ok(),
        "copy --keep-both must succeed, exit code {}: {} {}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert_eq!(
        count_files(&dest),
        2,
        "both versions must end up in the destination: {} {}",
        reply.stdout,
        reply.stderr
    );
    assert_eq!(
        fs::read_to_string(dest.join("both.txt")).unwrap(),
        "destination version\n",
        "the file that was already there must be untouched"
    );
    assert!(
        find_with_content(&dest, b"source version\n").is_some(),
        "the kept second copy must hold the source bytes: {} {}",
        reply.stdout,
        reply.stderr
    );
    assert!(src.exists(), "a copy must leave the source in place");
}

// docs/architecture.md: "Errors are sent back as messages and never crash the crate."
// crates/files/file-mover/README.md: "Missing sources, bad destination directories, conflicts and other per-file errors list the path and reason. If every file is skipped, the terminal exits with code `1` and prints all skips to stderr."
#[test]
fn missing_file_is_reported_as_an_error() {
    let home = Home::new();
    let base = home.path().join("missing");
    let dest = base.join("dest");
    fs::create_dir_all(&dest).unwrap();
    let base = abs(&base);
    let dest = base.join("dest");
    let missing = base.join("nope-gone.txt");

    let reply = home.run(&["file-mover", "copy", s(&dest), s(&missing)]);

    assert_all_skipped(
        &reply,
        &[(&missing, "No such file or directory (os error 2)")],
    );
    assert_eq!(
        count_files(&dest),
        0,
        "nothing may be copied when a source is missing"
    );
}

// crates/files/file-mover/manifest.toml: "Home trash root (auto uses XDG_DATA_HOME or HOME), or an absolute path to a trash root with files and info folders"
#[test]
fn trash_puts_files_in_the_configured_trash_root() {
    let home = Home::new();
    let root = set_trash_root(&home);
    let base = home.path().join("trash-one");
    let src = base.join("tobin.txt");
    write_file(&src, "bin me\n");
    let src = abs(&src);

    let reply = home.run(&["file-mover", "trash", s(&src)]);

    assert!(
        reply.ok(),
        "trash must succeed, exit code {}: {} {}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert!(!src.exists(), "a trashed file must leave its old place");
    assert!(
        find_with_content(&root, b"bin me\n").is_some(),
        "the file must land inside the configured trash root: {} {}",
        reply.stdout,
        reply.stderr
    );
    assert!(
        find_naming(&root.join("info"), b"tobin.txt", false).is_some(),
        "the info folder must hold a record naming where the file came from: {} {}",
        reply.stdout,
        reply.stderr
    );
}

// crates/files/file-mover/README.md: "`delete --confirm <file>...` needs approval in a terminal or the GUI."
// docs/rules.md: "At the terminal prompt, enter `y` or `yes`. Case and surrounding whitespace are ignored. End of input declines."
#[test]
fn delete_without_a_yes_deletes_nothing() {
    let home = Home::new();
    let root = set_trash_root(&home);
    let base = home.path().join("no-yes");
    let src = base.join("keep-me.txt");
    write_file(&src, "keep me safe\n");
    let src = abs(&src);
    let setup = home.run(&["file-mover", "trash", s(&src)]);
    assert!(
        setup.ok(),
        "setup: trash must succeed: {} {}",
        setup.stdout,
        setup.stderr
    );
    let (entry, info) = trash_entry(&root, b"keep me safe\n");

    let reply = home.run_with_terminal(&["file-mover", "delete", "--confirm", s(&entry)], "n");

    assert!(
        reply.stdout.contains("Run?"),
        "au must ask for approval at the terminal: code={} {} {}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert_eq!(
        reply.code, 1,
        "a refused delete must not report success: {} {}",
        reply.stdout, reply.stderr
    );
    assert_eq!(
        fs::read_to_string(&entry).unwrap(),
        "keep me safe\n",
        "without a yes nothing may be permanently deleted: {} {}",
        reply.stdout,
        reply.stderr
    );
    assert!(
        info.is_file(),
        "without a yes the trash info file must stay: {} {}",
        reply.stdout,
        reply.stderr
    );
}

// crates/files/file-mover/manifest.toml: "Permanently delete entries in the trash files/ folder and their matching info files after user approval: delete --confirm <trash-file>..."
#[test]
fn delete_with_a_yes_removes_trash_files() {
    let home = Home::new();
    let root = set_trash_root(&home);
    let base = home.path().join("with-yes");
    let src = base.join("purge-me.txt");
    write_file(&src, "purge me now\n");
    let src = abs(&src);
    let setup = home.run(&["file-mover", "trash", s(&src)]);
    assert!(
        setup.ok(),
        "setup: trash must succeed: {} {}",
        setup.stdout,
        setup.stderr
    );
    let (entry, info) = trash_entry(&root, b"purge me now\n");

    let reply = home.run_with_terminal(&["file-mover", "delete", "--confirm", s(&entry)], "y");

    assert!(
        reply.ok(),
        "delete after the yes must succeed, exit code {}: {} {}",
        reply.code,
        reply.stdout,
        reply.stderr
    );
    assert!(
        reply.stdout.contains("\"Delete\"") && reply.stdout.contains(s(&entry)),
        "the reply must report the deleted trash entry: {}",
        reply.stdout
    );
    assert!(!src.exists(), "the original file must not come back");
    assert!(
        !entry.exists(),
        "the trash entry must be gone for good: {} {}",
        reply.stdout,
        reply.stderr
    );
    assert!(
        !info.exists(),
        "the trash info file must be gone for good: {} {}",
        reply.stdout,
        reply.stderr
    );
    assert!(
        find_with_content(home.path(), b"purge me now\n").is_none(),
        "the file must be gone from disk for good: {} {}",
        reply.stdout,
        reply.stderr
    );
}

// crates/files/file-mover/README.md: "A failed copy never loses the file."
// crates/files/file-mover/README.md: "It copies and verifies the file before removing the source, so it can work across filesystems. `move` also verifies a copy before removing its source."
#[test]
fn a_move_that_cannot_complete_keeps_the_file() {
    let home = Home::new();
    let base = home.path().join("never-lost");
    let dest = base.join("dest");
    fs::create_dir_all(&dest).unwrap();
    let src = base.join("block.txt");
    write_file(&src, "never lose me\n");
    let (dest, src) = (abs(&dest), abs(&src));
    // Planning accepts the empty destination. The copy itself then fails,
    // because nothing can be created in it.
    fs::set_permissions(&dest, fs::Permissions::from_mode(0o555)).unwrap();

    let reply = home.run(&["file-mover", "move", s(&dest), s(&src)]);

    assert_all_skipped(&reply, &[(&src, "Permission denied (os error 13)")]);
    assert_eq!(
        fs::read_to_string(&src).unwrap(),
        "never lose me\n",
        "the original must survive a move whose copy fails"
    );
    assert_eq!(
        count_files(&dest),
        0,
        "a move whose copy fails must leave no partial copy"
    );
}

// crates/files/file-mover/README.md: "JSON records in `<install>/file-mover/records/<epoch-ms>-<job-key>` keep the operations, skips and stop state after the replies in `jobs/` expire."
#[test]
fn job_record_shows_what_it_did() {
    let home = Home::new();
    let base = home.path().join("record-test");
    let dest = base.join("dest");
    fs::create_dir_all(&dest).unwrap();
    let src = base.join("record-src.txt");
    write_file(&src, "record me\n");
    let (dest, src) = (abs(&dest), abs(&src));

    let before = now_ms();
    let reply = home.run(&["file-mover", "copy", s(&dest), s(&src)]);
    let after = now_ms();

    assert!(
        reply.ok(),
        "copy must succeed, exit code {}: {} {}",
        reply.code,
        reply.stdout,
        reply.stderr
    );

    let records = home.path().join("file-mover").join("records");
    let record_path = fs::read_dir(&records)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", records.display()))
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect::<Vec<PathBuf>>();
    assert_eq!(
        record_path.len(),
        1,
        "one record must be kept in {}: {record_path:?}",
        records.display()
    );
    let bytes = fs::read(&record_path[0]).unwrap();
    let record: serde_json::Value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|error| panic!("{} is not JSON: {error}", record_path[0].display()));

    let operations = record["operations"]
        .as_array()
        .expect("the record must list operations");
    assert_eq!(operations.len(), 1, "the record must list one copy");
    let operation = &operations[0];
    assert_eq!(operation["action"], "Copy", "the record must name the action");
    assert_eq!(operation["source"], s(&src), "the record must name the source");
    assert_eq!(
        operation["destination"],
        s(&dest.join("record-src.txt")),
        "the record must name the target"
    );
    let time_ms = operation["time_ms"]
        .as_u64()
        .expect("the record must hold the time in milliseconds");
    assert!(
        before <= time_ms && time_ms <= after,
        "the record time {time_ms} must fall between {before} and {after}"
    );
    assert_eq!(operation["bytes"], "record me\n".len());
    assert_eq!(record["skipped"], serde_json::json!([]));
    assert_eq!(record["stopped"], false);
}
