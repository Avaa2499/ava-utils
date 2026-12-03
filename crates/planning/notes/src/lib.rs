//! Saves, changes and finds notes.
//!
//! See README.md for the rules.
//!
//! Each note is one plain Markdown file, `<title>.md`, in the notes folder (setting `folder`,
//! relative to the crate's data folder unless absolute).
//! The title is the file name without `.md`; the body is the file's text, untouched.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use au_core::{Ctx, Level};

/// Default for the `folder` setting, as in manifest.toml.
const DEFAULT_FOLDER: &str = "notes";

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

/// Runs one request against the notes folder. The folder is created if missing.
pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let dir = notes_dir(ctx);
    match request {
        Request::Create { title, body } => {
            let note = create(&dir, &title, &body)?;
            ctx.log(Level::Info, &format!("created note {title:?}"));
            Ok(Response::Saved(note))
        }
        Request::Change {
            title,
            new_title,
            new_body,
        } => {
            let note = change(&dir, &title, new_title.as_deref(), new_body.as_deref())?;
            if note.title != title {
                ctx.log(
                    Level::Info,
                    &format!("renamed note {title:?} to {:?}", note.title),
                );
            } else {
                ctx.log(Level::Info, &format!("changed note {title:?}"));
            }
            Ok(Response::Saved(note))
        }
        Request::FindByTitle { query } => {
            let (notes, unreadable) = find_by_title(&dir, &query, ctx)?;
            for (path, reason) in &unreadable {
                ctx.log(
                    Level::Yellow,
                    &format!("cannot read {}: {reason}", path.display()),
                );
            }
            Ok(Response::Found { notes, unreadable })
        }
        Request::Delete { title } => {
            delete(&dir, &title)?;
            ctx.log(Level::Info, &format!("deleted note {title:?}"));
            Ok(Response::Deleted { title })
        }
    }
}

/// The notes folder: the `folder` setting, relative to the data folder unless absolute.
fn notes_dir(ctx: &dyn Ctx<Response>) -> PathBuf {
    let folder = ctx
        .setting("folder")
        .filter(|f| !f.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_FOLDER.to_string());
    ctx.data_dir().join(folder)
}

/// Checks that a title maps to exactly one plain file name in the folder.
fn check_title(title: &str) -> Result<(), Error> {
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
fn create(dir: &Path, title: &str, body: &str) -> Result<Note, Error> {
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
fn change(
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
fn find_by_title(
    dir: &Path,
    query: &str,
    ctx: &mut dyn Ctx<Response>,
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
        ctx.progress();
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
fn delete(dir: &Path, title: &str) -> Result<(), Error> {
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
    use au_core::TestCtx;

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
        fn ctx(&self) -> TestCtx<Response> {
            TestCtx::new(self.0.join("data"))
        }
        fn notes(&self) -> PathBuf {
            self.0.join("data").join(DEFAULT_FOLDER)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn create_req(title: &str, body: &str) -> Request {
        Request::Create {
            title: title.into(),
            body: body.into(),
        }
    }

    fn change_req(title: &str, new_title: Option<&str>, new_body: Option<&str>) -> Request {
        Request::Change {
            title: title.into(),
            new_title: new_title.map(Into::into),
            new_body: new_body.map(Into::into),
        }
    }

    fn find(ctx: &mut TestCtx<Response>, query: &str) -> (Vec<Note>, Vec<(PathBuf, String)>) {
        let request = Request::FindByTitle {
            query: query.into(),
        };
        match run(request, ctx).unwrap() {
            Response::Found { notes, unreadable } => (notes, unreadable),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn create_writes_plain_markdown_file_in_data_folder() {
        let t = TempDir::new("create");
        let mut ctx = t.ctx();
        let r = run(create_req("Shopping", "# Shopping\n- milk\n"), &mut ctx).unwrap();
        assert_eq!(
            r,
            Response::Saved(Note {
                title: "Shopping".into(),
                body: "# Shopping\n- milk\n".into()
            })
        );
        assert_eq!(
            fs::read_to_string(t.notes().join("Shopping.md")).unwrap(),
            "# Shopping\n- milk\n"
        );
        assert_eq!(ctx.logs.len(), 1);
        assert_eq!(ctx.logs[0].level, Level::Info);
    }

    #[test]
    fn folder_setting_relative_and_absolute() {
        let t = TempDir::new("setting");
        let mut ctx = t.ctx().with_setting("folder", "mine");
        run(create_req("A", "a"), &mut ctx).unwrap();
        assert!(t.0.join("data").join("mine").join("A.md").is_file());

        let abs = t.0.join("elsewhere");
        let mut ctx = t.ctx().with_setting("folder", abs.to_str().unwrap());
        run(create_req("B", "b"), &mut ctx).unwrap();
        assert!(abs.join("B.md").is_file());
    }

    #[test]
    fn create_never_overwrites() {
        let t = TempDir::new("nooverwrite");
        let mut ctx = t.ctx();
        run(create_req("A", "one"), &mut ctx).unwrap();
        assert!(matches!(
            run(create_req("A", "two"), &mut ctx),
            Err(Error::AlreadyExists { .. })
        ));
        assert_eq!(fs::read_to_string(t.notes().join("A.md")).unwrap(), "one");
    }

    #[test]
    fn change_body_and_title() {
        let t = TempDir::new("change");
        let mut ctx = t.ctx();
        run(create_req("Old", "x"), &mut ctx).unwrap();
        let r = run(change_req("Old", None, Some("y")), &mut ctx).unwrap();
        assert_eq!(
            r,
            Response::Saved(Note {
                title: "Old".into(),
                body: "y".into()
            })
        );
        let r = run(change_req("Old", Some("New"), None), &mut ctx).unwrap();
        assert_eq!(
            r,
            Response::Saved(Note {
                title: "New".into(),
                body: "y".into()
            })
        );
        assert!(!t.notes().join("Old.md").exists());
        assert_eq!(fs::read_to_string(t.notes().join("New.md")).unwrap(), "y");
    }

    #[test]
    fn change_missing_or_onto_existing_fails() {
        let t = TempDir::new("changefail");
        let mut ctx = t.ctx();
        assert!(matches!(
            run(change_req("Nope", None, Some("b")), &mut ctx),
            Err(Error::NotFound { .. })
        ));
        run(create_req("A", "a"), &mut ctx).unwrap();
        run(create_req("B", "b"), &mut ctx).unwrap();
        assert!(matches!(
            run(change_req("A", Some("B"), None), &mut ctx),
            Err(Error::AlreadyExists { .. })
        ));
        assert_eq!(fs::read_to_string(t.notes().join("B.md")).unwrap(), "b");
        assert_eq!(fs::read_to_string(t.notes().join("A.md")).unwrap(), "a");
    }

    #[test]
    fn find_by_title_ignores_case_and_other_files() {
        let t = TempDir::new("find");
        let mut ctx = t.ctx();
        run(create_req("Work plan", "w"), &mut ctx).unwrap();
        run(create_req("Holiday PLAN", "h"), &mut ctx).unwrap();
        run(create_req("Recipes", "r"), &mut ctx).unwrap();
        fs::write(t.notes().join("readme.txt"), "x").unwrap();
        fs::write(t.notes().join(".hidden.md"), "x").unwrap();
        let (notes, bad) = find(&mut ctx, "plan");
        assert!(bad.is_empty());
        let titles: Vec<_> = notes.iter().map(|n| n.title.as_str()).collect();
        assert_eq!(titles, ["Holiday PLAN", "Work plan"]);
        let (all, _) = find(&mut ctx, "");
        assert_eq!(all.len(), 3);
        assert!(ctx.progress_calls >= 5);
    }

    #[test]
    fn find_matches_title_not_body() {
        let t = TempDir::new("titleonly");
        let mut ctx = t.ctx();
        run(create_req("Groceries", "remember the plan"), &mut ctx).unwrap();
        let (notes, _) = find(&mut ctx, "plan");
        assert!(notes.is_empty());
    }

    #[test]
    fn unreadable_note_does_not_hide_others() {
        let t = TempDir::new("unreadable");
        let mut ctx = t.ctx();
        run(create_req("Good", "fine"), &mut ctx).unwrap();
        fs::write(t.notes().join("Bad.md"), [0xff, 0xfe, 0x00]).unwrap();
        let (notes, bad) = find(&mut ctx, "");
        assert_eq!(notes.len(), 1);
        assert_eq!(bad.len(), 1);
        assert!(ctx.logs.iter().any(|l| l.level == Level::Yellow));
    }

    #[test]
    fn missing_folder_finds_nothing() {
        let t = TempDir::new("missing");
        let mut ctx = t.ctx();
        let (notes, bad) = find(&mut ctx, "");
        assert!(notes.is_empty() && bad.is_empty());
    }

    #[test]
    fn delete_only_named_note() {
        let t = TempDir::new("delete");
        let mut ctx = t.ctx();
        run(create_req("A", "a"), &mut ctx).unwrap();
        run(create_req("B", "b"), &mut ctx).unwrap();
        let r = run(Request::Delete { title: "A".into() }, &mut ctx).unwrap();
        assert_eq!(r, Response::Deleted { title: "A".into() });
        assert!(t.notes().join("B.md").exists());
        assert!(matches!(
            run(Request::Delete { title: "A".into() }, &mut ctx),
            Err(Error::NotFound { .. })
        ));
    }

    #[test]
    fn bad_titles_rejected() {
        let t = TempDir::new("badtitle");
        let mut ctx = t.ctx();
        for title in ["", "  ", "../x", "a/b", ".hidden", "a\nb", "a\\b"] {
            let err = run(create_req(title, "x"), &mut ctx).unwrap_err();
            assert!(matches!(err, Error::BadTitle { .. }), "{title:?}");
            assert!(!err.to_string().is_empty());
        }
        run(create_req("Ideas: 2026 (draft)", "x"), &mut ctx).unwrap();
    }

    #[test]
    fn no_temp_files_left_behind() {
        let t = TempDir::new("tmp");
        let mut ctx = t.ctx();
        run(create_req("A", "a"), &mut ctx).unwrap();
        run(change_req("A", None, Some("b")), &mut ctx).unwrap();
        let names: Vec<_> = fs::read_dir(t.notes())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["A.md"]);
    }
}
