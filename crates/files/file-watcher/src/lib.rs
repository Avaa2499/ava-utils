//! Reports file changes in watched folders the moment they happen.
//!
//! One command, [`Request::Watch`]: each burst of edits is sent with `ctx.emit` as a
//! [`Response::Changes`] holding the paths that were added, changed or removed. The
//! watch returns [`Response::Stopped`] once `ctx.stopping()` is true. See README.md.
//!
//! The kernel (inotify, through `notify`) tells us about each change: nothing polls.
//! Each folder is watched on its own (not recursively through `notify`), so the folder
//! crates write to is never watched at all.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use au_core::{Ctx, Level};
use notify::event::{EventKind, ModifyKind, RenameMode};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};

/// How often the watch checks `ctx.stopping()` and reports progress.
const TICK: Duration = Duration::from_millis(200);
const DEFAULT_QUIET_MS: u64 = 500;
const DEFAULT_MAX_DELAY_MS: u64 = 5000;

/// One variant per command in manifest.toml.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Watch these folders, with everything below them, until asked to stop.
    Watch { folders: Vec<PathBuf> },
}

/// The paths that changed during one burst of edits. Each path is in at most one list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    pub added: Vec<PathBuf>,
    pub changed: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.changed.is_empty() && self.removed.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    /// One burst of changes (emitted).
    Changes(Changes),
    /// Some changes may have been missed (the kernel queue overflowed, or a folder
    /// could not be watched). A file-finder rescan of `path` (or of every watched
    /// folder when `path` is `None`) catches up (emitted).
    Missed {
        path: Option<PathBuf>,
        reason: String,
    },
    /// The watch was asked to stop; every pending change was emitted first (returned).
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The request names no folders.
    NoFolders,
    /// A folder does not exist or is not a folder.
    NotAFolder(PathBuf),
    /// A folder to watch is inside the folder crates write to.
    InsideIgnored { folder: PathBuf, ignored: PathBuf },
    /// A setting is not a whole number of milliseconds.
    BadSetting { name: String, value: String },
    /// The quiet period is zero, or longer than the max delay.
    BadTimings,
    /// The kernel watch could not be set up, or ended.
    Watch { path: PathBuf, reason: String },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFolders => write!(f, "no folders to watch"),
            Self::NotAFolder(p) => write!(f, "not a folder: {}", p.display()),
            Self::InsideIgnored { folder, ignored } => write!(
                f,
                "{} is inside {}, where crates write",
                folder.display(),
                ignored.display()
            ),
            Self::BadSetting { name, value } => {
                write!(f, "setting {name} must be milliseconds, got {value:?}")
            }
            Self::BadTimings => write!(f, "quiet_ms must be above zero and at most max_delay_ms"),
            Self::Watch { path, reason } => write!(f, "cannot watch {}: {reason}", path.display()),
        }
    }
}

impl std::error::Error for Error {}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    match request {
        Request::Watch { folders } => watch(folders, ctx),
    }
}

fn setting_ms(ctx: &dyn Ctx<Response>, name: &str, default: u64) -> Result<u64, Error> {
    match ctx.setting(name) {
        None => Ok(default),
        Some(value) => value.trim().parse().map_err(|_| Error::BadSetting {
            name: name.to_string(),
            value,
        }),
    }
}

/// Where crates write: the install folder, which holds every crate's own folder (so it
/// is the parent of this crate's folder), plus config.toml and flows/.
fn crates_data_root(data_dir: &Path) -> PathBuf {
    data_dir.parent().unwrap_or(data_dir).to_path_buf()
}

fn check(folders: &[PathBuf], ignore: &Path) -> Result<(), Error> {
    if folders.is_empty() {
        return Err(Error::NoFolders);
    }
    for folder in folders {
        if !fs::metadata(folder).map(|m| m.is_dir()).unwrap_or(false) {
            return Err(Error::NotAFolder(folder.clone()));
        }
        if folder.starts_with(ignore) {
            return Err(Error::InsideIgnored {
                folder: folder.clone(),
                ignored: ignore.to_path_buf(),
            });
        }
    }
    Ok(())
}

fn watch(folders: Vec<PathBuf>, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let quiet = Duration::from_millis(setting_ms(ctx, "quiet_ms", DEFAULT_QUIET_MS)?);
    let max_delay = Duration::from_millis(setting_ms(ctx, "max_delay_ms", DEFAULT_MAX_DELAY_MS)?);
    if quiet.is_zero() || quiet > max_delay {
        return Err(Error::BadTimings);
    }
    let ignore = crates_data_root(ctx.data_dir());
    check(&folders, &ignore)?;

    let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
    let watcher = RecommendedWatcher::new(
        move |event| {
            let _ = tx.send(event);
        },
        notify::Config::default(),
    )
    .map_err(|e| Error::Watch {
        path: PathBuf::new(),
        reason: e.to_string(),
    })?;
    let mut tree = Tree {
        watcher,
        ignore,
        watched: HashSet::new(),
    };
    for folder in &folders {
        tree.watch_dir(folder).map_err(|reason| Error::Watch {
            path: folder.clone(),
            reason,
        })?;
        // Folders below the top one that cannot be watched are reported, not fatal.
        let mut missed = Vec::new();
        tree.watch_below(folder, &mut Vec::new(), &mut missed);
        for (path, reason) in missed {
            report_missed(ctx, Some(path), reason);
        }
    }
    ctx.log(
        Level::Info,
        &format!(
            "watching {} folders ({} with subfolders)",
            folders.len(),
            tree.watched.len()
        ),
    );

    let mut pending = Pending::default();
    let mut first: Option<Instant> = None;
    let mut last = Instant::now();
    loop {
        ctx.progress();
        if ctx.stopping() {
            flush(&mut pending, ctx);
            ctx.log(Level::Info, "stopped");
            return Ok(Response::Stopped);
        }
        let mut wait = TICK;
        if let Some(start) = first {
            let deadline = (last + quiet).min(start + max_delay);
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                first = None;
                flush(&mut pending, ctx);
                continue;
            }
            wait = wait.min(left);
        }
        match rx.recv_timeout(wait) {
            Ok(Ok(event)) => {
                let mut missed = Vec::new();
                handle(&mut tree, &mut pending, event, &mut missed);
                for (path, reason) in missed {
                    report_missed(ctx, path, reason);
                }
                if !pending.is_empty() {
                    last = Instant::now();
                    first.get_or_insert(last);
                }
            }
            Ok(Err(e)) => report_missed(ctx, e.paths.first().cloned(), e.to_string()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                flush(&mut pending, ctx);
                let reason = "the kernel watch ended".to_string();
                ctx.log(Level::Red, &reason);
                return Err(Error::Watch {
                    path: PathBuf::new(),
                    reason,
                });
            }
        }
    }
}

fn report_missed(ctx: &mut dyn Ctx<Response>, path: Option<PathBuf>, reason: String) {
    let place = path
        .as_ref()
        .map_or("every watched folder".to_string(), |p| {
            p.display().to_string()
        });
    ctx.log(
        Level::Yellow,
        &format!("changes may be missed in {place}: {reason}"),
    );
    ctx.emit(Response::Missed { path, reason });
}

/// Emits what is pending, if anything.
fn flush(pending: &mut Pending, ctx: &mut dyn Ctx<Response>) {
    let changes = std::mem::take(pending).into_changes();
    if !changes.is_empty() {
        ctx.emit(Response::Changes(changes));
    }
}

/// The kernel watches, one per folder.
struct Tree {
    watcher: RecommendedWatcher,
    ignore: PathBuf,
    watched: HashSet<PathBuf>,
}

impl Tree {
    fn is_ignored(&self, path: &Path) -> bool {
        path.starts_with(&self.ignore)
    }

    fn watch_dir(&mut self, dir: &Path) -> Result<(), String> {
        if self.is_ignored(dir) || self.watched.contains(dir) {
            return Ok(());
        }
        self.watcher
            .watch(dir, RecursiveMode::NonRecursive)
            .map_err(|e| e.to_string())?;
        self.watched.insert(dir.to_path_buf());
        Ok(())
    }

    /// Watches every folder below `dir` (not following links) and collects every path
    /// found into `found`, so files made before their folder was watched are not lost.
    fn watch_below(
        &mut self,
        dir: &Path,
        found: &mut Vec<PathBuf>,
        missed: &mut Vec<(PathBuf, String)>,
    ) {
        let mut stack = vec![dir.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let entries = match fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(e) => {
                    missed.push((dir, e.to_string()));
                    continue;
                }
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if self.is_ignored(&path) {
                    continue;
                }
                found.push(path.clone());
                if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    match self.watch_dir(&path) {
                        Ok(()) => stack.push(path),
                        Err(reason) => missed.push((path, reason)),
                    }
                }
            }
        }
    }

    fn forget(&mut self, path: &Path) {
        let gone: Vec<PathBuf> = self
            .watched
            .iter()
            .filter(|w| w.starts_with(path))
            .cloned()
            .collect();
        for dir in gone {
            // The kernel drops the watch of a removed folder by itself; for a folder
            // moved away we drop it here. Errors only mean it is already gone.
            let _ = self.watcher.unwatch(&dir);
            self.watched.remove(&dir);
        }
    }
}

fn handle(
    tree: &mut Tree,
    pending: &mut Pending,
    event: Event,
    missed: &mut Vec<(Option<PathBuf>, String)>,
) {
    if event.need_rescan() {
        missed.push((None, "kernel event queue overflowed".into()));
    }
    let kind = event.kind;
    let ignored: Vec<bool> = event.paths.iter().map(|p| tree.is_ignored(p)).collect();
    let mut both = event.paths.into_iter().zip(ignored);
    if kind == EventKind::Modify(ModifyKind::Name(RenameMode::Both)) {
        // Moved from one place to another: the old place loses it, the new gains it.
        if let Some((from, from_ignored)) = both.next()
            && !from_ignored
        {
            tree.forget(&from);
            pending.note(from, Seen::Removed);
        }
        for (to, to_ignored) in both {
            if !to_ignored {
                appeared(tree, pending, to, missed);
            }
        }
        return;
    }
    let paths: Vec<PathBuf> = both.filter(|(_, i)| !i).map(|(p, _)| p).collect();
    match kind {
        EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
            for path in paths {
                appeared(tree, pending, path, missed);
            }
        }
        EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
            for path in paths {
                tree.forget(&path);
                pending.note(path, Seen::Removed);
            }
        }
        EventKind::Modify(ModifyKind::Name(_)) => {
            // Unknown rename side: decide by whether the path is there now.
            for path in paths {
                if fs::symlink_metadata(&path).is_ok() {
                    appeared(tree, pending, path, missed);
                } else {
                    tree.forget(&path);
                    pending.note(path, Seen::Removed);
                }
            }
        }
        EventKind::Modify(_) => {
            for path in paths {
                pending.note(path, Seen::Changed);
            }
        }
        EventKind::Access(_) | EventKind::Any | EventKind::Other => {}
    }
}

fn appeared(
    tree: &mut Tree,
    pending: &mut Pending,
    path: PathBuf,
    missed: &mut Vec<(Option<PathBuf>, String)>,
) {
    let is_dir = fs::symlink_metadata(&path)
        .map(|m| m.is_dir())
        .unwrap_or(false);
    if is_dir {
        match tree.watch_dir(&path) {
            Ok(()) => {
                let mut found = Vec::new();
                let mut lost = Vec::new();
                tree.watch_below(&path, &mut found, &mut lost);
                for p in found {
                    pending.note(p, Seen::Added);
                }
                missed.extend(lost.into_iter().map(|(p, r)| (Some(p), r)));
            }
            Err(reason) => missed.push((Some(path.clone()), reason)),
        }
    }
    pending.note(path, Seen::Added);
}

/// One thing seen happen to a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    Added,
    Changed,
    Removed,
}

/// Changes of the current burst, folded so each path ends up in at most one list.
#[derive(Debug, Default)]
struct Pending(BTreeMap<PathBuf, Seen>);

impl Pending {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn note(&mut self, path: PathBuf, seen: Seen) {
        use Seen::*;
        let next = match (self.0.get(&path).copied(), seen) {
            (None, s) => Some(s),
            // Made and removed within the burst: nothing to tell.
            (Some(Added), Removed) => None,
            (Some(Added), _) => Some(Added),
            (Some(Changed), Removed) => Some(Removed),
            (Some(Changed), _) => Some(Changed),
            // Removed and back again: it was there before and is there now.
            (Some(Removed), Removed) => Some(Removed),
            (Some(Removed), _) => Some(Changed),
        };
        match next {
            Some(s) => {
                self.0.insert(path, s);
            }
            None => {
                self.0.remove(&path);
            }
        }
    }

    fn into_changes(self) -> Changes {
        let mut changes = Changes::default();
        for (path, seen) in self.0 {
            match seen {
                Seen::Added => changes.added.push(path),
                Seen::Changed => changes.changed.push(path),
                Seen::Removed => changes.removed.push(path),
            }
        }
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use au_core::TestCtx;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, Sender};
    use std::thread;

    /// A temp folder: `root/watched` to watch, `root/data/file-watcher` as data folder.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "file-watcher-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(path.join("watched")).expect("make temp dir");
            // Canonical, so paths match what the kernel reports.
            Self(fs::canonicalize(&path).expect("canonical temp dir"))
        }

        fn watched(&self) -> PathBuf {
            self.0.join("watched")
        }

        fn data_dir(&self) -> PathBuf {
            self.0.join("data").join("file-watcher")
        }

        fn ctx(&self) -> TestCtx<Response> {
            TestCtx::new(self.data_dir())
                .with_setting("quiet_ms", "200")
                .with_setting("max_delay_ms", "2000")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A [`TestCtx`] that also stops at a deadline (so no test can hang), tells the
    /// writer thread when the watch is set up, and when something was emitted.
    struct Bounded {
        inner: TestCtx<Response>,
        deadline: Instant,
        ready: Option<Sender<()>>,
        emits: Sender<()>,
    }

    impl Ctx<Response> for Bounded {
        fn progress(&mut self) {
            self.inner.progress();
            if let Some(ready) = self.ready.take() {
                let _ = ready.send(());
            }
        }
        fn setting(&self, name: &str) -> Option<String> {
            self.inner.setting(name)
        }
        fn log(&mut self, level: Level, message: &str) {
            self.inner.log(level, message);
        }
        fn data_dir(&self) -> &Path {
            self.inner.data_dir()
        }
        fn emit(&mut self, result: Response) {
            self.inner.emit(result);
            let _ = self.emits.send(());
        }
        fn stopping(&self) -> bool {
            self.inner.stopping() || Instant::now() >= self.deadline
        }
    }

    /// Runs a watch of `folders` for at most `limit`; `write` runs on another thread
    /// once the watch is set up and gets a receiver that ticks on each emit.
    fn watch_with<F>(
        inner: TestCtx<Response>,
        folders: Vec<PathBuf>,
        limit: Duration,
        write: F,
    ) -> (Result<Response, Error>, TestCtx<Response>)
    where
        F: FnOnce(&Receiver<()>) + Send + 'static,
    {
        let (ready_tx, ready_rx) = mpsc::channel();
        let (emit_tx, emit_rx) = mpsc::channel();
        let mut ctx = Bounded {
            inner,
            deadline: Instant::now() + limit,
            ready: Some(ready_tx),
            emits: emit_tx,
        };
        let writer = thread::spawn(move || {
            if ready_rx.recv_timeout(Duration::from_secs(5)).is_ok() {
                write(&emit_rx);
            }
        });
        let result = run(Request::Watch { folders }, &mut ctx);
        writer.join().expect("writer thread");
        (result, ctx.inner)
    }

    /// Folds every emitted change into one.
    fn merged(emitted: &[Response]) -> Changes {
        let mut pending = Pending::default();
        for r in emitted {
            if let Response::Changes(c) = r {
                for p in &c.added {
                    pending.note(p.clone(), Seen::Added);
                }
                for p in &c.changed {
                    pending.note(p.clone(), Seen::Changed);
                }
                for p in &c.removed {
                    pending.note(p.clone(), Seen::Removed);
                }
            }
        }
        pending.into_changes()
    }

    #[test]
    fn fold_keeps_one_entry_per_path() {
        let mut p = Pending::default();
        let a = PathBuf::from("/a");
        let b = PathBuf::from("/b");
        let c = PathBuf::from("/c");
        let d = PathBuf::from("/d");
        p.note(a.clone(), Seen::Added);
        p.note(a.clone(), Seen::Changed);
        p.note(b.clone(), Seen::Added);
        p.note(b.clone(), Seen::Removed);
        p.note(c.clone(), Seen::Removed);
        p.note(c.clone(), Seen::Added);
        p.note(d.clone(), Seen::Changed);
        p.note(d.clone(), Seen::Removed);
        assert_eq!(
            p.into_changes(),
            Changes {
                added: vec![a],
                changed: vec![c],
                removed: vec![d],
            }
        );
    }

    #[test]
    fn refuses_bad_requests() {
        let tmp = TempDir::new();
        let watch = |folders: Vec<PathBuf>| run(Request::Watch { folders }, &mut tmp.ctx());
        assert_eq!(watch(vec![]), Err(Error::NoFolders));
        let missing = tmp.0.join("missing");
        assert_eq!(
            watch(vec![missing.clone()]),
            Err(Error::NotAFolder(missing))
        );
        let data = tmp.0.join("data");
        assert_eq!(
            watch(vec![tmp.data_dir()]),
            Err(Error::InsideIgnored {
                folder: tmp.data_dir(),
                ignored: data,
            })
        );
    }

    #[test]
    fn refuses_bad_settings() {
        let tmp = TempDir::new();
        let request = || Request::Watch {
            folders: vec![tmp.watched()],
        };
        let mut ctx = tmp.ctx().with_setting("quiet_ms", "0");
        assert_eq!(run(request(), &mut ctx), Err(Error::BadTimings));
        let mut ctx = tmp.ctx().with_setting("quiet_ms", "3000");
        assert_eq!(run(request(), &mut ctx), Err(Error::BadTimings));
        let mut ctx = tmp.ctx().with_setting("max_delay_ms", "soon");
        assert_eq!(
            run(request(), &mut ctx),
            Err(Error::BadSetting {
                name: "max_delay_ms".into(),
                value: "soon".into(),
            })
        );
        assert!(ctx.emitted.is_empty());
    }

    #[test]
    fn reports_added_changed_removed() {
        let tmp = TempDir::new();
        let keep = tmp.watched().join("keep.txt");
        let gone = tmp.watched().join("gone.txt");
        let new = tmp.watched().join("new.txt");
        fs::write(&keep, "one").unwrap();
        fs::write(&gone, "one").unwrap();
        let (k, g, n) = (keep.clone(), gone.clone(), new.clone());
        let (result, ctx) = watch_with(
            tmp.ctx(),
            vec![tmp.watched()],
            Duration::from_millis(1500),
            move |_| {
                fs::write(&n, "hello").unwrap();
                fs::write(&k, "two").unwrap();
                fs::remove_file(&g).unwrap();
            },
        );
        assert_eq!(result, Ok(Response::Stopped));
        let changes = merged(&ctx.emitted);
        assert_eq!(changes.added, vec![new]);
        assert_eq!(changes.changed, vec![keep]);
        assert_eq!(changes.removed, vec![gone]);
        assert!(ctx.progress_calls > 1);
    }

    #[test]
    fn burst_becomes_one_message() {
        let tmp = TempDir::new();
        let mut inner = tmp.ctx();
        inner.stop_after_emits = Some(2);
        let dir = tmp.watched();
        let (result, ctx) = watch_with(
            inner,
            vec![tmp.watched()],
            Duration::from_millis(1500),
            move |_| {
                for i in 0..20 {
                    fs::write(dir.join(format!("f{i}")), "x").unwrap();
                }
            },
        );
        assert_eq!(result, Ok(Response::Stopped));
        assert_eq!(ctx.emitted.len(), 1);
        match &ctx.emitted[0] {
            Response::Changes(c) => assert_eq!(c.added.len(), 20),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn watches_new_subfolders_and_skips_where_crates_write() {
        let tmp = TempDir::new();
        let mut inner = tmp.ctx();
        inner.stop_after_emits = Some(2);
        // Watch the whole temp folder, which holds the crates' data folder.
        let data_file = tmp.data_dir().join("written-by-a-crate");
        let sub = tmp.watched().join("sub");
        let inner_file = sub.join("inner.txt");
        let (s, f) = (sub.clone(), inner_file.clone());
        let (result, ctx) = watch_with(
            inner,
            vec![tmp.0.clone()],
            Duration::from_secs(3),
            move |emits| {
                fs::write(&data_file, "x").unwrap();
                fs::create_dir(&s).unwrap();
                // Let the new folder's watch be set up before writing into it.
                let _ = emits.recv_timeout(Duration::from_secs(2));
                fs::write(&f, "x").unwrap();
            },
        );
        assert_eq!(result, Ok(Response::Stopped));
        assert_eq!(
            ctx.emitted,
            vec![
                Response::Changes(Changes {
                    added: vec![sub],
                    ..Changes::default()
                }),
                Response::Changes(Changes {
                    added: vec![inner_file],
                    ..Changes::default()
                }),
            ]
        );
    }

    #[test]
    fn rename_is_remove_plus_add() {
        let tmp = TempDir::new();
        let from = tmp.watched().join("from.txt");
        let to = tmp.watched().join("to.txt");
        fs::write(&from, "x").unwrap();
        let (a, b) = (from.clone(), to.clone());
        let (result, ctx) = watch_with(
            tmp.ctx(),
            vec![tmp.watched()],
            Duration::from_millis(1500),
            move |_| fs::rename(&a, &b).unwrap(),
        );
        assert_eq!(result, Ok(Response::Stopped));
        let changes = merged(&ctx.emitted);
        assert_eq!(changes.added, vec![to]);
        assert_eq!(changes.removed, vec![from]);
    }

    #[test]
    fn stop_sends_pending_changes() {
        let tmp = TempDir::new();
        let inner = tmp
            .ctx()
            .with_setting("quiet_ms", "30000")
            .with_setting("max_delay_ms", "30000");
        let f = tmp.watched().join("f");
        let g = f.clone();
        let (result, ctx) = watch_with(
            inner,
            vec![tmp.watched()],
            Duration::from_millis(800),
            move |_| fs::write(&g, "x").unwrap(),
        );
        assert_eq!(result, Ok(Response::Stopped));
        assert_eq!(merged(&ctx.emitted).added, vec![f]);
    }
}
