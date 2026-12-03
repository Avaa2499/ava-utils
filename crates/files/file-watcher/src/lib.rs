//! Reports file changes in watched folders the moment they happen.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! Input: a [`WatchRequest`] (folders to watch, folders to never watch, timings).
//! Output: [`Report`]s sent into a std channel the caller passes in. Each
//! [`Report::Changes`] holds the paths that were added, changed or removed during one
//! burst of edits.
//!
//! The kernel (inotify, through `notify`) tells us about each change: nothing polls.
//! Each folder is watched on its own (not recursively through `notify`), so ignored
//! folders, such as where crates write, are never watched at all.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::event::{EventKind, ModifyKind, RenameMode};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};

/// What to watch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchRequest {
    /// Folders to watch, with everything below them.
    pub folders: Vec<PathBuf>,
    /// Folders never to watch, such as the cache and state folders crates write to.
    pub ignore: Vec<PathBuf>,
    /// A burst ends once nothing has changed for this long.
    pub quiet_period: Duration,
    /// A burst that never goes quiet is still sent after this long.
    pub max_delay: Duration,
}

impl WatchRequest {
    /// A request with the default timings (0.5 s quiet period, 5 s max delay).
    pub fn new(folders: Vec<PathBuf>, ignore: Vec<PathBuf>) -> Self {
        Self {
            folders,
            ignore,
            quiet_period: Duration::from_millis(500),
            max_delay: Duration::from_secs(5),
        }
    }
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

/// What the watch hands out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    /// One burst of changes.
    Changes(Changes),
    /// Some changes may have been missed (the kernel queue overflowed, or a new folder
    /// could not be watched). A file-finder rescan of `path` (or of every watched
    /// folder when `path` is `None`) catches up.
    Missed {
        path: Option<PathBuf>,
        reason: String,
    },
}

/// Why a watch could not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchError {
    /// The request names no folders.
    NoFolders,
    /// A folder does not exist or is not a folder.
    NotAFolder(PathBuf),
    /// A folder to watch is inside a folder that must never be watched.
    InsideIgnored { folder: PathBuf, ignored: PathBuf },
    /// The quiet period is zero, or longer than the max delay.
    BadTimings,
    /// The kernel watch could not be set up.
    Watch { path: PathBuf, reason: String },
}

impl fmt::Display for WatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFolders => write!(f, "no folders to watch"),
            Self::NotAFolder(p) => write!(f, "not a folder: {}", p.display()),
            Self::InsideIgnored { folder, ignored } => write!(
                f,
                "{} is inside ignored folder {}",
                folder.display(),
                ignored.display()
            ),
            Self::BadTimings => write!(
                f,
                "quiet period must be above zero and at most the max delay"
            ),
            Self::Watch { path, reason } => write!(f, "cannot watch {}: {reason}", path.display()),
        }
    }
}

impl std::error::Error for WatchError {}

/// A running watch. Dropping it (or calling [`Watch::stop`]) stops watching and sends
/// any changes still waiting.
pub struct Watch {
    control: Sender<Msg>,
    worker: Option<JoinHandle<()>>,
}

impl Watch {
    /// Stops watching and waits until the last changes are sent.
    pub fn stop(mut self) {
        self.shut_down();
    }

    fn shut_down(&mut self) {
        let _ = self.control.send(Msg::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.shut_down();
    }
}

enum Msg {
    Event(notify::Result<Event>),
    Stop,
}

/// Starts watching. Reports go to `out` until the returned [`Watch`] is dropped or
/// `out`'s receiver is gone.
pub fn watch(request: WatchRequest, out: Sender<Report>) -> Result<Watch, WatchError> {
    check(&request)?;
    let (tx, rx) = mpsc::channel::<Msg>();
    let handler_tx = tx.clone();
    let watcher = RecommendedWatcher::new(
        move |event| {
            let _ = handler_tx.send(Msg::Event(event));
        },
        notify::Config::default(),
    )
    .map_err(|e| WatchError::Watch {
        path: PathBuf::new(),
        reason: e.to_string(),
    })?;

    let mut tree = Tree {
        watcher,
        ignore: request.ignore.clone(),
        watched: HashSet::new(),
    };
    for folder in &request.folders {
        tree.watch_dir(folder).map_err(|reason| WatchError::Watch {
            path: folder.clone(),
            reason,
        })?;
        // Folders below the top one that cannot be watched are reported, not fatal.
        let mut missed = Vec::new();
        tree.watch_below(folder, &mut Vec::new(), &mut missed);
        for (path, reason) in missed {
            let _ = out.send(Report::Missed {
                path: Some(path),
                reason,
            });
        }
    }

    let worker = thread::Builder::new()
        .name("file-watcher".into())
        .spawn(move || run(tree, rx, out, request.quiet_period, request.max_delay))
        .map_err(|e| WatchError::Watch {
            path: PathBuf::new(),
            reason: e.to_string(),
        })?;
    Ok(Watch {
        control: tx,
        worker: Some(worker),
    })
}

fn check(request: &WatchRequest) -> Result<(), WatchError> {
    if request.folders.is_empty() {
        return Err(WatchError::NoFolders);
    }
    if request.quiet_period.is_zero() || request.quiet_period > request.max_delay {
        return Err(WatchError::BadTimings);
    }
    for folder in &request.folders {
        if !fs::metadata(folder).map(|m| m.is_dir()).unwrap_or(false) {
            return Err(WatchError::NotAFolder(folder.clone()));
        }
        if let Some(ignored) = request.ignore.iter().find(|i| folder.starts_with(i)) {
            return Err(WatchError::InsideIgnored {
                folder: folder.clone(),
                ignored: ignored.clone(),
            });
        }
    }
    Ok(())
}

/// The kernel watches, one per folder.
struct Tree {
    watcher: RecommendedWatcher,
    ignore: Vec<PathBuf>,
    watched: HashSet<PathBuf>,
}

impl Tree {
    fn is_ignored(&self, path: &Path) -> bool {
        self.ignore.iter().any(|i| path.starts_with(i))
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

fn run(
    mut tree: Tree,
    rx: Receiver<Msg>,
    out: Sender<Report>,
    quiet: Duration,
    max_delay: Duration,
) {
    let mut pending = Pending::default();
    let mut first: Option<Instant> = None;
    let mut last = Instant::now();
    loop {
        let msg = match first {
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(start) => {
                let deadline = (last + quiet).min(start + max_delay);
                rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            }
        };
        match msg {
            Ok(Msg::Event(Ok(event))) => {
                let mut missed = Vec::new();
                handle(&mut tree, &mut pending, event, &mut missed);
                for (path, reason) in missed {
                    if out.send(Report::Missed { path, reason }).is_err() {
                        return;
                    }
                }
                if !pending.is_empty() {
                    last = Instant::now();
                    first.get_or_insert(last);
                }
            }
            Ok(Msg::Event(Err(e))) => {
                let report = Report::Missed {
                    path: e.paths.first().cloned(),
                    reason: e.to_string(),
                };
                if out.send(report).is_err() {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                first = None;
                if !flush(&mut pending, &out) {
                    return;
                }
            }
            Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => {
                flush(&mut pending, &out);
                return;
            }
        }
    }
}

/// Sends what is pending. Returns false when nobody listens any more.
fn flush(pending: &mut Pending, out: &Sender<Report>) -> bool {
    let changes = std::mem::take(pending).into_changes();
    changes.is_empty() || out.send(Report::Changes(changes)).is_ok()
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
    use std::sync::atomic::{AtomicUsize, Ordering};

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
            fs::create_dir_all(&path).expect("make temp dir");
            // Canonical, so paths match what the kernel reports.
            Self(fs::canonicalize(&path).expect("canonical temp dir"))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn request(folders: Vec<PathBuf>, ignore: Vec<PathBuf>) -> WatchRequest {
        WatchRequest {
            folders,
            ignore,
            quiet_period: Duration::from_millis(200),
            max_delay: Duration::from_secs(2),
        }
    }

    /// Collects every change sent within `wait`.
    fn collect(rx: &Receiver<Report>, wait: Duration) -> Changes {
        let mut pending = Pending::default();
        let end = Instant::now() + wait;
        while let Ok(report) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if let Report::Changes(c) = report {
                for p in c.added {
                    pending.note(p, Seen::Added);
                }
                for p in c.changed {
                    pending.note(p, Seen::Changed);
                }
                for p in c.removed {
                    pending.note(p, Seen::Removed);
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
        let (tx, _rx) = mpsc::channel();
        assert!(matches!(
            watch(request(vec![], vec![]), tx.clone()),
            Err(WatchError::NoFolders)
        ));
        let missing = tmp.0.join("missing");
        assert_eq!(
            watch(request(vec![missing.clone()], vec![]), tx.clone()).err(),
            Some(WatchError::NotAFolder(missing))
        );
        let inner = tmp.0.join("cache");
        fs::create_dir(&inner).unwrap();
        assert!(matches!(
            watch(request(vec![inner], vec![tmp.0.clone()]), tx.clone()),
            Err(WatchError::InsideIgnored { .. })
        ));
        let mut bad = request(vec![tmp.0.clone()], vec![]);
        bad.quiet_period = Duration::ZERO;
        assert!(matches!(watch(bad, tx), Err(WatchError::BadTimings)));
    }

    #[test]
    fn reports_added_changed_removed() {
        let tmp = TempDir::new();
        let keep = tmp.0.join("keep.txt");
        let gone = tmp.0.join("gone.txt");
        fs::write(&keep, "one").unwrap();
        fs::write(&gone, "one").unwrap();
        let (tx, rx) = mpsc::channel();
        let w = watch(request(vec![tmp.0.clone()], vec![]), tx).unwrap();

        let new = tmp.0.join("new.txt");
        fs::write(&new, "hello").unwrap();
        fs::write(&keep, "two").unwrap();
        fs::remove_file(&gone).unwrap();

        let changes = collect(&rx, Duration::from_secs(1));
        assert_eq!(changes.added, vec![new]);
        assert_eq!(changes.changed, vec![keep]);
        assert_eq!(changes.removed, vec![gone]);
        w.stop();
    }

    #[test]
    fn burst_becomes_one_message() {
        let tmp = TempDir::new();
        let (tx, rx) = mpsc::channel();
        let w = watch(request(vec![tmp.0.clone()], vec![]), tx).unwrap();
        for i in 0..20 {
            fs::write(tmp.0.join(format!("f{i}")), "x").unwrap();
        }
        let first = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        match first {
            Report::Changes(c) => assert_eq!(c.added.len(), 20),
            other => panic!("unexpected {other:?}"),
        }
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
        w.stop();
    }

    #[test]
    fn watches_new_subfolders_and_skips_ignored() {
        let tmp = TempDir::new();
        let cache = tmp.0.join("cache");
        fs::create_dir(&cache).unwrap();
        let (tx, rx) = mpsc::channel();
        let w = watch(request(vec![tmp.0.clone()], vec![cache.clone()]), tx).unwrap();

        fs::write(cache.join("written-by-a-crate"), "x").unwrap();
        let sub = tmp.0.join("sub");
        fs::create_dir(&sub).unwrap();
        // Let the new folder's watch be set up before writing into it.
        let first = collect(&rx, Duration::from_millis(600));
        assert_eq!(first.added, vec![sub.clone()]);

        let inner = sub.join("inner.txt");
        fs::write(&inner, "x").unwrap();
        let second = collect(&rx, Duration::from_millis(600));
        assert_eq!(second.added, vec![inner]);
        assert!(second.changed.is_empty() && second.removed.is_empty());
        w.stop();
    }

    #[test]
    fn rename_is_remove_plus_add() {
        let tmp = TempDir::new();
        let from = tmp.0.join("from.txt");
        let to = tmp.0.join("to.txt");
        fs::write(&from, "x").unwrap();
        let (tx, rx) = mpsc::channel();
        let w = watch(request(vec![tmp.0.clone()], vec![]), tx).unwrap();
        fs::rename(&from, &to).unwrap();
        let changes = collect(&rx, Duration::from_secs(1));
        assert_eq!(changes.added, vec![to]);
        assert_eq!(changes.removed, vec![from]);
        w.stop();
    }

    #[test]
    fn stop_sends_pending_changes() {
        let tmp = TempDir::new();
        let (tx, rx) = mpsc::channel();
        let mut req = request(vec![tmp.0.clone()], vec![]);
        req.quiet_period = Duration::from_secs(30);
        req.max_delay = Duration::from_secs(30);
        let w = watch(req, tx).unwrap();
        let f = tmp.0.join("f");
        fs::write(&f, "x").unwrap();
        thread::sleep(Duration::from_millis(200));
        w.stop();
        let changes = collect(&rx, Duration::from_millis(100));
        assert_eq!(changes.added, vec![f]);
    }
}
