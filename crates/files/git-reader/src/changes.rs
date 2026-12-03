use super::*;
use gix::Count;
use gix::diff::index::ChangeRef;
use gix::status::{Item, UntrackedFiles, index_worktree::iter::Summary, tree_index::TrackRenames};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) fn untracked(ctx: &dyn Ctx<Response>) -> Result<UntrackedFiles, Error> {
    match ctx.setting("untracked").as_deref() {
        None | Some("files") => Ok(UntrackedFiles::Files),
        Some("folders") => Ok(UntrackedFiles::Collapsed),
        Some("none") => Ok(UntrackedFiles::None),
        Some(value) => Err(Error::InvalidSetting(value.into())),
    }
}

pub(super) fn read(
    repo: &mut gix::Repository,
    untracked: UntrackedFiles,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) -> Result<Vec<Change>, Error> {
    if repo.workdir().is_none() {
        return Err(Error::NoWorktree);
    }
    let mut config = repo.config_snapshot_mut();
    // Enable the walk before the crate setting picks its reporting mode.
    config.set_raw_value("status.showUntrackedFiles", "all")?;
    let filters: Vec<_> = config
        .sections_by_name("filter")
        .into_iter()
        .flatten()
        .map(|section| section.id())
        .collect();
    if !filters.is_empty() {
        for id in filters {
            config.remove_section_by_id(id);
        }
        warn(
            ctx,
            warnings,
            "Skipped external Git filters during worktree comparison".into(),
        );
    }
    // The snapshot only changes the configuration in memory.
    let repo = config.commit_auto_rollback()?;
    let repo = repo.clone().into_sync();
    let interrupted = Arc::new(AtomicBool::new(false));
    let root = gix::progress::tree::Root::new();
    let progress = root.add_child("Check index entries");
    let scanned = progress.counter();
    let changes_seen = std::sync::atomic::AtomicUsize::new(0);
    let mut reported = 0;
    let mut report = |ctx: &mut dyn Ctx<Response>| {
        let finished = scanned.load(Ordering::Relaxed) + changes_seen.load(Ordering::Relaxed);
        for _ in reported..finished {
            ctx.progress();
        }
        reported = finished;
    };
    let mut changes = std::thread::scope(|scope| {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let flag = &interrupted;
        let changes_seen = &changes_seen;
        let worker = std::thread::Builder::new().spawn_scoped(scope, move || {
            let result = scan(&repo, untracked, progress, flag.clone(), changes_seen);
            let _ = sender.send(result);
        })?;
        let result = loop {
            report(ctx);
            if ctx.stopping() {
                interrupted.store(true, Ordering::Relaxed);
            }
            match receiver.recv_timeout(Duration::from_millis(25)) {
                Ok(result) => break result,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    break Err(io::Error::other("Git status worker ended without a result").into());
                }
            }
        };
        worker
            .join()
            .map_err(|_| io::Error::other("Git status worker failed"))?;
        result
    })?;
    report(ctx);
    check_stopping(ctx)?;
    changes.sort_unstable();
    Ok(changes)
}

fn scan(
    repo: &gix::ThreadSafeRepository,
    untracked: UntrackedFiles,
    progress: gix::progress::tree::Item,
    interrupted: Arc<AtomicBool>,
    changes_seen: &std::sync::atomic::AtomicUsize,
) -> Result<Vec<Change>, Error> {
    let repo = repo.to_thread_local();
    let mut changes = Vec::new();
    let status = repo
        .status(progress)?
        .untracked_files(untracked)
        .tree_index_track_renames(TrackRenames::Disabled)
        .should_interrupt_owned(interrupted.clone())
        .into_iter(Vec::new())?;
    for item in status {
        if interrupted.load(Ordering::Relaxed) {
            return Err(Error::Stopped);
        }
        let item = item?;
        let path = item.location().to_vec();
        let (location, kind) = match item {
            Item::TreeIndex(change) => (
                ChangeLocation::Staged,
                match change {
                    ChangeRef::Addition { .. } | ChangeRef::Rewrite { .. } => ChangeKind::Added,
                    ChangeRef::Deletion { .. } => ChangeKind::Deleted,
                    ChangeRef::Modification {
                        previous_entry_mode,
                        entry_mode,
                        ..
                    // Git file types occupy the high mode bits. An executable-bit
                    // change is still a modification to a regular file.
                    } if previous_entry_mode.bits() & 0o170000 != entry_mode.bits() & 0o170000 => {
                        ChangeKind::TypeChanged
                    }
                    ChangeRef::Modification { .. } => ChangeKind::Modified,
                },
            ),
            Item::IndexWorktree(change) => (
                ChangeLocation::Worktree,
                match change.summary() {
                    Some(Summary::Added) => ChangeKind::Untracked,
                    Some(Summary::Removed) => ChangeKind::Deleted,
                    Some(Summary::TypeChange) => ChangeKind::TypeChanged,
                    Some(Summary::Conflict) => ChangeKind::Conflicted,
                    Some(Summary::IntentToAdd) => ChangeKind::IntentToAdd,
                    Some(Summary::Modified | Summary::Copied | Summary::Renamed) => {
                        ChangeKind::Modified
                    }
                    None => continue,
                },
            ),
        };
        changes_seen.fetch_add(1, Ordering::Relaxed);
        changes.push(Change {
            path,
            location,
            kind,
        });
    }
    Ok(changes)
}
