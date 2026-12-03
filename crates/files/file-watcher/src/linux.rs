use super::*;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fd::OwnedFd;
use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
use rustix::io::Errno;
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::time::Instant;

const MASK: WatchFlags = WatchFlags::CREATE
    .union(WatchFlags::DELETE)
    .union(WatchFlags::MOVE)
    .union(WatchFlags::DELETE_SELF)
    .union(WatchFlags::MOVE_SELF)
    .union(WatchFlags::MODIFY)
    .union(WatchFlags::CLOSE_WRITE)
    .union(WatchFlags::ATTRIB)
    .union(WatchFlags::ONLYDIR)
    .union(WatchFlags::DONT_FOLLOW)
    .union(WatchFlags::EXCL_UNLINK);

// Ctx provides a stop flag without a wakeup descriptor.
const STOP_INTERVAL: Duration = Duration::from_millis(100);

pub(super) fn watch(
    folders: Vec<PathBuf>,
    data: PathBuf,
    skipped: Vec<Skipped>,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let quiet = delay(ctx, "quiet_ms", "500")?;
    let max_delay = delay(ctx, "max_delay_ms", "5000")?;
    let install = ctx.setting("install_dir").unwrap_or_else(|| ".".into());
    let install_path = data.parent().unwrap_or(&data).join(&install);
    let install_path = install_path
        .canonicalize()
        .ok()
        .filter(|path| !install.is_empty() && path.is_dir())
        .ok_or(Error::InvalidSetting {
            name: "install_dir",
            value: install,
        })?;

    let fd =
        inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK).map_err(io::Error::from)?;
    let mut watcher = Watcher {
        fd: &fd,
        paths: HashMap::new(),
        excluded: [install_path, data],
        skipped,
    };
    let mut roots = Vec::new();
    for folder in folders {
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        match folder.canonicalize() {
            Ok(path) => roots.push(path),
            Err(error) => skip(folder, error, &mut watcher.skipped, ctx),
        }
    }
    roots.sort();
    roots.dedup();
    roots.retain(|root| {
        if watcher.excludes(root) {
            skip(
                root.clone(),
                "inside the install or data folder",
                &mut watcher.skipped,
                ctx,
            );
            return false;
        }
        true
    });
    watcher.add_roots(&roots, ctx);

    if !watcher.paths.is_empty() && !ctx.stopping() {
        ctx.log(Level::Info, "Watching folders for changes");
    }
    let mut buffer = [MaybeUninit::uninit(); 8192];
    let mut reader = inotify::Reader::new(&fd, &mut buffer);
    let mut burst = Burst::default();

    while !ctx.stopping() {
        let now = Instant::now();
        let remaining = burst.remaining(now, quiet, max_delay);
        if remaining == Some(Duration::ZERO) || watcher.paths.is_empty() {
            burst.emit(ctx);
            if watcher.paths.is_empty() {
                break;
            }
            continue;
        }
        if reader.is_buffer_empty() && !wait(&fd, remaining.unwrap_or(STOP_INTERVAL))? {
            continue;
        }
        if ctx.stopping() {
            break;
        }
        let event = match reader.next() {
            Ok(event) => event,
            Err(Errno::INTR | Errno::AGAIN) => continue,
            Err(error) => return Err(io::Error::from(error).into()),
        };
        let received = Instant::now();
        ctx.progress();
        if event.events().contains(ReadFlags::QUEUE_OVERFLOW) {
            skip(
                PathBuf::new(),
                "inotify queue overflowed; rescan the watched folders",
                &mut watcher.skipped,
                ctx,
            );
            burst.emit(ctx);
            watcher.remove_tree(Path::new("/"), ctx);
            watcher.add_roots(&roots, ctx);
        } else if let Some(change) = watcher.change(event, ctx) {
            burst.record(change, received);
        }
    }

    // Deliver changes already read when a stop arrives during a burst.
    burst.emit(ctx);
    Ok(Response::Stopped {
        skipped: watcher.skipped,
    })
}

fn delay(ctx: &dyn Ctx<Response>, name: &'static str, default: &str) -> Result<Duration, Error> {
    let value = ctx.setting(name).unwrap_or_else(|| default.into());
    value
        .parse::<u64>()
        .map(Duration::from_millis)
        .map_err(|_| Error::InvalidSetting { name, value })
}

fn wait(fd: &OwnedFd, remaining: Duration) -> io::Result<bool> {
    let timeout = Timespec {
        tv_sec: 0,
        tv_nsec: remaining.min(STOP_INTERVAL).subsec_nanos().into(),
    };
    let mut fds = [PollFd::new(fd, PollFlags::IN)];
    match poll(&mut fds, Some(&timeout)) {
        Ok(0) | Err(Errno::INTR) => Ok(false),
        Ok(_) if fds[0].revents().contains(PollFlags::IN) => Ok(true),
        Ok(_) => Err(io::Error::other("inotify descriptor is unreadable")),
        Err(error) => Err(error.into()),
    }
}

struct Watcher<'a> {
    fd: &'a OwnedFd,
    paths: HashMap<i32, PathBuf>,
    excluded: [PathBuf; 2],
    skipped: Vec<Skipped>,
}

impl Watcher<'_> {
    fn excludes(&self, path: &Path) -> bool {
        self.excluded
            .iter()
            .any(|excluded| path.starts_with(excluded))
    }

    fn add_roots(&mut self, roots: &[PathBuf], ctx: &mut dyn Ctx<Response>) {
        for root in roots {
            if ctx.stopping() {
                break;
            }
            self.add_tree(root.clone(), ctx);
        }
    }

    fn add_tree(&mut self, root: PathBuf, ctx: &mut dyn Ctx<Response>) {
        let mut pending = vec![root];
        while let Some(folder) = pending.pop() {
            if ctx.stopping() {
                break;
            }
            ctx.progress();
            // Check again before registration in case an ancestor became a symlink.
            let add = || -> io::Result<Option<i32>> {
                if self.excludes(&folder) || folder.canonicalize()? != folder {
                    return Ok(None);
                }
                Ok(Some(inotify::add_watch(self.fd, &folder, MASK)?))
            };
            let wd = match add() {
                Ok(Some(wd)) => wd,
                Ok(None) => continue,
                Err(error) => {
                    skip(folder, error, &mut self.skipped, ctx);
                    continue;
                }
            };
            let std::collections::hash_map::Entry::Vacant(watch) = self.paths.entry(wd) else {
                continue;
            };
            watch.insert(folder.clone());

            match fs::read_dir(&folder) {
                Ok(entries) => {
                    for entry in entries {
                        if ctx.stopping() {
                            break;
                        }
                        ctx.progress();
                        match entry.and_then(|entry| Ok((entry.path(), entry.file_type()?))) {
                            Ok((path, kind)) if kind.is_dir() => pending.push(path),
                            Ok(_) => {}
                            Err(error) => skip(folder.clone(), error, &mut self.skipped, ctx),
                        }
                    }
                }
                Err(error) => skip(folder, error, &mut self.skipped, ctx),
            }
        }
    }

    fn remove_tree(&mut self, root: &Path, ctx: &mut dyn Ctx<Response>) {
        self.paths.retain(|wd, path| {
            if !path.starts_with(root) {
                return true;
            }
            ctx.progress();
            match inotify::remove_watch(self.fd, *wd) {
                Ok(()) | Err(Errno::INVAL) => {}
                Err(error) => skip(path.clone(), error, &mut self.skipped, ctx),
            }
            false
        });
    }

    fn change(&mut self, event: inotify::Event<'_>, ctx: &mut dyn Ctx<Response>) -> Option<Change> {
        let flags = event.events();
        let folder = self.paths.get(&event.wd())?;
        let self_event = event.file_name().is_none();
        let path = match event.file_name() {
            Some(name) => folder.join(OsStr::from_bytes(name.to_bytes())),
            None => folder.clone(),
        };
        if self.excludes(&path) {
            return None;
        }
        let kind = if flags.intersects(
            ReadFlags::DELETE
                | ReadFlags::DELETE_SELF
                | ReadFlags::MOVED_FROM
                | ReadFlags::MOVE_SELF
                | ReadFlags::UNMOUNT
                | ReadFlags::IGNORED,
        ) {
            if self_event || flags.contains(ReadFlags::ISDIR) {
                self.remove_tree(&path, ctx);
            }
            ChangeKind::Removed
        } else if flags.intersects(ReadFlags::CREATE | ReadFlags::MOVED_TO) {
            if flags.contains(ReadFlags::ISDIR) {
                self.add_tree(path.clone(), ctx);
            }
            ChangeKind::Added
        } else if flags.intersects(ReadFlags::MODIFY | ReadFlags::CLOSE_WRITE | ReadFlags::ATTRIB) {
            ChangeKind::Changed
        } else {
            return None;
        };
        Some(Change { path, kind })
    }
}

#[derive(Default)]
struct Burst {
    changes: BTreeMap<PathBuf, ChangeKind>,
    times: Option<(Instant, Instant)>,
}

impl Burst {
    fn record(&mut self, change: Change, now: Instant) {
        let times = self.times.get_or_insert((now, now));
        times.1 = now;
        let kind = self.changes.entry(change.path).or_insert(change.kind);
        if (*kind, change.kind) != (ChangeKind::Added, ChangeKind::Changed) {
            *kind = change.kind;
        }
    }

    fn remaining(&self, now: Instant, quiet: Duration, max_delay: Duration) -> Option<Duration> {
        let (first, last) = self.times?;
        Some(
            quiet
                .saturating_sub(now.duration_since(last))
                .min(max_delay.saturating_sub(now.duration_since(first))),
        )
    }

    fn emit(&mut self, ctx: &mut dyn Ctx<Response>) {
        if self.times.take().is_some() {
            let changes = std::mem::take(&mut self.changes)
                .into_iter()
                .map(|(path, kind)| Change { path, kind })
                .collect();
            ctx.emit(Response::Changes { changes });
        }
    }
}
