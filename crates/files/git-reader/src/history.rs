use super::*;
use gix::{ObjectId, Repository, bstr::BStr, diff::tree, objs::TreeRefIter};
use jiff::{Timestamp, tz::TimeZone};

pub(super) struct TimeRange {
    since: Option<i64>,
    until: Option<i64>,
}

impl TimeRange {
    pub fn new(since: Option<i64>, until: Option<i64>) -> Result<Self, Error> {
        if since.zip(until).is_some_and(|(since, until)| since > until) {
            return Err(Error::InvalidTimeRange);
        }
        Ok(Self { since, until })
    }

    fn contains(&self, time: i64) -> bool {
        self.since.is_none_or(|since| time >= since) && self.until.is_none_or(|until| time <= until)
    }
}

fn visit(
    repo: &Repository,
    start: Option<&str>,
    range: TimeRange,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
    mut visit: impl FnMut(gix::Commit<'_>, i64, &mut dyn Ctx<Response>, &mut Vec<String>),
) -> Result<(), Error> {
    let tip = match start {
        Some(start) => {
            repo.rev_parse_single(BStr::new(start))?
                .object()?
                .peel_to_commit()?
                .id
        }
        None => match repo.head()?.id() {
            Some(id) => id.object()?.peel_to_commit()?.id,
            None => return Ok(()),
        },
    };
    for entry in repo.rev_walk([tip]).all()? {
        check_stopping(ctx)?;
        ctx.progress();
        let commit = entry.and_then(|entry| entry.object());
        match commit {
            Ok(commit) => match commit.time() {
                Ok(time) => match time.seconds.checked_mul(1000) {
                    Some(ms) if range.contains(ms) => visit(commit, ms, ctx, warnings),
                    Some(_) => {}
                    None => warn(
                        ctx,
                        warnings,
                        format!(
                            "Commit {} has a time outside the supported range",
                            commit.id
                        ),
                    ),
                },
                Err(error) => warn(
                    ctx,
                    warnings,
                    format!("Cannot read commit {} time: {error}", commit.id),
                ),
            },
            Err(error) => warn(ctx, warnings, format!("Cannot read history entry: {error}")),
        }
    }
    check_stopping(ctx)
}

pub(super) fn commits(
    repo: &Repository,
    start: Option<&str>,
    range: TimeRange,
    limit: Option<u64>,
    files: bool,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) -> Result<Vec<Commit>, Error> {
    let mut candidates = Vec::<(i64, ObjectId)>::new();
    visit(repo, start, range, ctx, warnings, |commit, ms, _, _| {
        candidates.push((ms, commit.id));
    })?;
    // A parent can have a newer timestamp than its child.
    candidates.sort_unstable_by(|(time_a, id_a), (time_b, id_b)| {
        time_b.cmp(time_a).then_with(|| id_a.cmp(id_b))
    });
    let limit = limit.unwrap_or(u64::MAX);
    let mut commits = Vec::new();
    for (committed_ms, id) in candidates {
        if commits.len() as u64 == limit {
            break;
        }
        check_stopping(ctx)?;
        ctx.progress();
        let read = || -> gix::Result<Commit> {
            let commit = repo.find_commit(id)?;
            let decoded = commit.decode()?;
            let author = decoded.author()?;
            Ok(Commit {
                id: id.to_string(),
                parents: decoded.parents().map(|id| id.to_string()).collect(),
                author_name: author.name.to_vec(),
                author_email: author.email.to_vec(),
                committed_ms,
                message: decoded.message.to_vec(),
                files: None,
            })
        };
        match read() {
            Ok(mut commit) => {
                if files {
                    commit.files = read_files(repo, id, ctx, warnings);
                }
                commits.push(commit);
            }
            Err(error) => warn(ctx, warnings, format!("Cannot read commit {id}: {error}")),
        }
    }
    check_stopping(ctx)?;
    Ok(commits)
}

pub(super) fn summary(
    repo: &Repository,
    range: TimeRange,
    zone: &TimeZone,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) -> Result<Summary, Error> {
    let mut summary = Summary::default();
    visit(
        repo,
        None,
        range,
        ctx,
        warnings,
        |commit, ms, ctx, warnings| {
            let Ok(day) = Timestamp::from_millisecond(ms)
                .and_then(|stamp| stamp.to_zoned_datetime(zone.clone()).start_of_day())
            else {
                warn(
                    ctx,
                    warnings,
                    format!("Commit {} has a day outside the supported range", commit.id),
                );
                return;
            };
            let day = day.timestamp().as_millisecond();
            if let Some(files) = read_files(repo, commit.id, ctx, warnings) {
                for file in files {
                    summary.total += 1;
                    *summary.by_day.entry(day).or_default() += 1;
                    *summary.by_file.entry(file).or_default() += 1;
                }
            }
        },
    )?;
    Ok(summary)
}

fn read_files(
    repo: &Repository,
    id: ObjectId,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) -> Option<Vec<Vec<u8>>> {
    match file_diff(repo, id, ctx) {
        Ok(files) => Some(files),
        Err(_) if ctx.stopping() => None,
        Err(error) => {
            warn(
                ctx,
                warnings,
                format!("Cannot read changed files for commit {id}: {error}"),
            );
            None
        }
    }
}

fn file_diff(
    repo: &Repository,
    id: ObjectId,
    ctx: &mut dyn Ctx<Response>,
) -> gix::Result<Vec<Vec<u8>>> {
    let commit = repo.find_commit(id)?;
    let tree = commit.tree()?;
    let base = match commit.parent_ids().next() {
        // Compare merges to their first parent.
        Some(parent) => repo.find_commit(parent)?.tree()?,
        None => repo.empty_tree(),
    };
    let mut changes = FileChanges {
        paths: tree::Recorder::default(),
        files: Vec::new(),
        ctx,
    };
    gix::diff::tree(
        TreeRefIter::from_bytes(&base.data, base.id.kind()),
        TreeRefIter::from_bytes(&tree.data, tree.id.kind()),
        tree::State::default(),
        repo,
        &mut changes,
    )
    .map_err(gix::Error::from_error)?;
    changes.files.sort_unstable();
    changes.files.dedup();
    Ok(changes.files)
}

struct FileChanges<'ctx> {
    paths: tree::Recorder,
    files: Vec<Vec<u8>>,
    ctx: &'ctx mut dyn Ctx<Response>,
}

impl tree::Visit for FileChanges<'_> {
    fn pop_front_tracked_path_and_set_current(&mut self) {
        self.paths.pop_front_tracked_path_and_set_current();
    }

    fn push_back_tracked_path_component(&mut self, component: &BStr) {
        self.paths.push_back_tracked_path_component(component);
    }

    fn push_path_component(&mut self, component: &BStr) {
        self.paths.push_path_component(component);
    }

    fn pop_path_component(&mut self) {
        self.paths.pop_path_component();
    }

    fn visit(&mut self, change: tree::visit::Change) -> tree::visit::Action {
        if self.ctx.stopping() {
            return ControlFlow::Break(());
        }
        self.ctx.progress();
        if !change.entry_mode().is_tree() {
            self.files.push(self.paths.path().to_vec());
        }
        ControlFlow::Continue(())
    }
}
