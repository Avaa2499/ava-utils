//! Saves, changes and finds notes.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! Each note is one plain Markdown file, `<title>.md`, in a folder the caller gives.
//! The title is the file name without `.md`; the body is the file's text, untouched.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// One stored note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub title: String,
    pub body: String,
}

/// What the crate is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Save a new note. Fails if a note with this title already exists.
    Create { title: String, body: String },
    /// Change an existing note: new body, new title, or both.
    Change {
        title: String,
        new_title: Option<String>,
        new_body: Option<String>,
    },
    /// Find notes whose title contains this text (case-insensitive). Empty finds all.
    FindByTitle { query: String },
    /// Delete a note. Only done when asked for by name.
    Delete { title: String },
}

/// What the crate gives back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    /// The note as stored after a create or change.
    Saved(Note),
    /// Notes found, sorted by title. `unreadable` lists files that matched but could not be read.
    Found {
        notes: Vec<Note>,
        unreadable: Vec<(PathBuf, String)>,
    },
    Deleted {
        title: String,
    },
}

/// Everything that can go wrong.
#[derive(Debug)]
pub enum Error {
    /// The title cannot be used as a file name.
    BadTitle {
        title: String,
        reason: &'static str,
    },
    AlreadyExists {
        title: String,
    },
    NotFound {
        title: String,
    },
    Io {
        path: PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadTitle { title, reason } => write!(f, "bad note title {title:?}: {reason}"),
            Error::AlreadyExists { title } => write!(f, "note {title:?} already exists"),
            Error::NotFound { title } => write!(f, "note {title:?} not found"),
            Error::Io { path, source } => write!(f, "{}: {source}", path.display()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Runs one request against the notes folder `dir`. The folder is created if missing.
pub fn run(dir: &Path, request: Request) -> Result<Response, Error> {
    match request {
        Request::Create { title, body } => create(dir, &title, &body).map(Response::Saved),
        Request::Change {
            title,
            new_title,
            new_body,
        } => change(dir, &title, new_title.as_deref(), new_body.as_deref()).map(Response::Saved),
        Request::FindByTitle { query } => {
            let (notes, unreadable) = find_by_title(dir, &query)?;
            Ok(Response::Found { notes, unreadable })
        }
        Request::Delete { title } => delete(dir, &title).map(|()| Response::Deleted { title }),
    }
}

/// Checks that a title maps to exactly one plain file name in the folder.
pub fn check_title(title: &str) -> Result<(), Error> {
    let bad = |reason| {
        Err(Error::BadTitle {
            title: title.to_string(),
            reason,
        })
    };
    if title.trim().is_empty() {
        return bad("empty");
    }
    if title.starts_with('.') {
        return bad("starts with a dot");
    }
    if title.contains(['/', '\\', '\0']) {
        return bad("contains a slash or NUL");
    }
    if title.chars().any(char::is_control) {
        return bad("contains a control character");
    }
    if title.len() > 250 {
        return bad("longer than 250 bytes");
    }
    Ok(())
}

fn note_path(dir: &Path, title: &str) -> Result<PathBuf, Error> {
    check_title(title)?;
    Ok(dir.join(format!("{title}.md")))
}

/// Saves a new note. Never overwrites an existing one.
pub fn create(dir: &Path, title: &str, body: &str) -> Result<Note, Error> {
    let path = note_path(dir, title)?;
    fs::create_dir_all(dir).map_err(io_err(dir))?;
    if path.exists() {
        return Err(Error::AlreadyExists {
            title: title.to_string(),
        });
    }
    write_atomic(&path, body.as_bytes())?;
    Ok(Note {
        title: title.to_string(),
        body: body.to_string(),
    })
}

/// Changes an existing note's body, title, or both.
pub fn change(
    dir: &Path,
    title: &str,
    new_title: Option<&str>,
    new_body: Option<&str>,
) -> Result<Note, Error> {
    let path = note_path(dir, title)?;
    let old_body = match fs::read_to_string(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(Error::NotFound {
                title: title.to_string(),
            });
        }
        Err(e) => return Err(io_err(&path)(e)),
    };
    let body = new_body.map_or(old_body, str::to_string);
    let final_title = new_title.unwrap_or(title);
    let final_path = note_path(dir, final_title)?;
    if final_path != path {
        if final_path.exists() {
            return Err(Error::AlreadyExists {
                title: final_title.to_string(),
            });
        }
        // Write the new file first, then remove the old one: a crash leaves two copies, never none.
        write_atomic(&final_path, body.as_bytes())?;
        fs::remove_file(&path).map_err(io_err(&path))?;
        sync_dir(dir);
    } else if new_body.is_some() {
        write_atomic(&path, body.as_bytes())?;
    }
    Ok(Note {
        title: final_title.to_string(),
        body,
    })
}

/// Finds notes whose title contains `query`, ignoring case. A missing folder means no notes.
/// Files that cannot be read are listed separately and do not stop the others.
#[allow(clippy::type_complexity)]
pub fn find_by_title(
    dir: &Path,
    query: &str,
) -> Result<(Vec<Note>, Vec<(PathBuf, String)>), Error> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), Vec::new())),
        Err(e) => return Err(io_err(dir)(e)),
    };
    let query = query.to_lowercase();
    let mut notes = Vec::new();
    let mut unreadable = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io_err(dir))?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(title) = name.strip_suffix(".md") else {
            continue;
        };
        if title.is_empty() || title.starts_with('.') || !title.to_lowercase().contains(&query) {
            continue;
        }
        if !path.is_file() {
            continue;
        }
        match fs::read_to_string(&path) {
            Ok(body) => notes.push(Note {
                title: title.to_string(),
                body,
            }),
            Err(e) => unreadable.push((path, e.to_string())),
        }
    }
    notes.sort_by(|a, b| a.title.cmp(&b.title));
    Ok((notes, unreadable))
}

/// Deletes one note by its exact title.
pub fn delete(dir: &Path, title: &str) -> Result<(), Error> {
    let path = note_path(dir, title)?;
    match fs::remove_file(&path) {
        Ok(()) => {
            sync_dir(dir);
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(Error::NotFound {
            title: title.to_string(),
        }),
        Err(e) => Err(io_err(&path)(e)),
    }
}

/// Writes `data` to `path` so a crash leaves either the old file or the new one:
/// temp file in the same folder, fsync, rename over, fsync the folder.
fn write_atomic(path: &Path, data: &[u8]) -> Result<(), Error> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let tmp = dir.join(format!(
        ".{name}.tmp-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if let Err(source) = result {
        let _ = fs::remove_file(&tmp);
        return Err(Error::Io {
            path: path.to_path_buf(),
            source,
        });
    }
    sync_dir(dir);
    Ok(())
}

/// Best effort: makes a rename or delete durable. Not every platform can open a folder.
fn sync_dir(dir: &Path) {
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            static N: AtomicU64 = AtomicU64::new(0);
            let p = std::env::temp_dir().join(format!(
                "notes-test-{tag}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn create_writes_plain_markdown_file() {
        let t = TempDir::new("create");
        let dir = t.0.join("notes");
        let n = create(&dir, "Shopping", "# Shopping\n- milk\n").unwrap();
        assert_eq!(n.title, "Shopping");
        assert_eq!(
            fs::read_to_string(dir.join("Shopping.md")).unwrap(),
            "# Shopping\n- milk\n"
        );
    }

    #[test]
    fn create_never_overwrites() {
        let t = TempDir::new("nooverwrite");
        create(&t.0, "A", "one").unwrap();
        assert!(matches!(
            create(&t.0, "A", "two"),
            Err(Error::AlreadyExists { .. })
        ));
        assert_eq!(fs::read_to_string(t.0.join("A.md")).unwrap(), "one");
    }

    #[test]
    fn change_body_and_title() {
        let t = TempDir::new("change");
        create(&t.0, "Old", "x").unwrap();
        let n = change(&t.0, "Old", None, Some("y")).unwrap();
        assert_eq!(n.body, "y");
        let n = change(&t.0, "Old", Some("New"), None).unwrap();
        assert_eq!(
            n,
            Note {
                title: "New".into(),
                body: "y".into()
            }
        );
        assert!(!t.0.join("Old.md").exists());
        assert_eq!(fs::read_to_string(t.0.join("New.md")).unwrap(), "y");
    }

    #[test]
    fn change_missing_or_onto_existing_fails() {
        let t = TempDir::new("changefail");
        assert!(matches!(
            change(&t.0, "Nope", None, Some("b")),
            Err(Error::NotFound { .. })
        ));
        create(&t.0, "A", "a").unwrap();
        create(&t.0, "B", "b").unwrap();
        assert!(matches!(
            change(&t.0, "A", Some("B"), None),
            Err(Error::AlreadyExists { .. })
        ));
        assert_eq!(fs::read_to_string(t.0.join("B.md")).unwrap(), "b");
    }

    #[test]
    fn find_by_title_ignores_case_and_other_files() {
        let t = TempDir::new("find");
        create(&t.0, "Work plan", "w").unwrap();
        create(&t.0, "Holiday PLAN", "h").unwrap();
        create(&t.0, "Recipes", "r").unwrap();
        fs::write(t.0.join("readme.txt"), "x").unwrap();
        fs::write(t.0.join(".hidden.md"), "x").unwrap();
        let (notes, bad) = find_by_title(&t.0, "plan").unwrap();
        assert!(bad.is_empty());
        let titles: Vec<_> = notes.iter().map(|n| n.title.as_str()).collect();
        assert_eq!(titles, ["Holiday PLAN", "Work plan"]);
        let (all, _) = find_by_title(&t.0, "").unwrap();
        assert_eq!(all.len(), 3);
    }

    #[test]
    fn unreadable_note_does_not_hide_others() {
        let t = TempDir::new("unreadable");
        create(&t.0, "Good", "fine").unwrap();
        fs::write(t.0.join("Bad.md"), [0xff, 0xfe, 0x00]).unwrap();
        let (notes, bad) = find_by_title(&t.0, "").unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(bad.len(), 1);
    }

    #[test]
    fn missing_folder_finds_nothing() {
        let t = TempDir::new("missing");
        let (notes, _) = find_by_title(&t.0.join("nope"), "").unwrap();
        assert!(notes.is_empty());
    }

    #[test]
    fn delete_only_named_note() {
        let t = TempDir::new("delete");
        create(&t.0, "A", "a").unwrap();
        create(&t.0, "B", "b").unwrap();
        let r = run(&t.0, Request::Delete { title: "A".into() }).unwrap();
        assert_eq!(r, Response::Deleted { title: "A".into() });
        assert!(t.0.join("B.md").exists());
        assert!(matches!(delete(&t.0, "A"), Err(Error::NotFound { .. })));
    }

    #[test]
    fn bad_titles_rejected() {
        for title in ["", "  ", "../x", "a/b", ".hidden", "a\nb", "a\\b"] {
            assert!(
                matches!(check_title(title), Err(Error::BadTitle { .. })),
                "{title:?}"
            );
        }
        check_title("Ideas: 2026 (draft)").unwrap();
    }

    #[test]
    fn no_temp_files_left_behind() {
        let t = TempDir::new("tmp");
        create(&t.0, "A", "a").unwrap();
        change(&t.0, "A", None, Some("b")).unwrap();
        let names: Vec<_> = fs::read_dir(&t.0)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["A.md"]);
    }

    #[test]
    fn run_round_trip() {
        let t = TempDir::new("run");
        run(
            &t.0,
            Request::Create {
                title: "T".into(),
                body: "b".into(),
            },
        )
        .unwrap();
        let r = run(&t.0, Request::FindByTitle { query: "t".into() }).unwrap();
        assert_eq!(
            r,
            Response::Found {
                notes: vec![Note {
                    title: "T".into(),
                    body: "b".into()
                }],
                unreadable: vec![]
            }
        );
    }
}
