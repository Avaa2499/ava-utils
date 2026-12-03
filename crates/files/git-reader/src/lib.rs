//! Reads a git repo's commits, branches and uncommitted changes.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! Input: a repo folder, opened with [`open`], then a question: [`Repo::branches`],
//! [`Repo::commits`], [`Repo::changes`] or [`Repo::summary`]. Output: plain data
//! ([`Branch`], [`Commit`], [`Change`], [`Summary`]).
//!
//! It reads the repo through `gix` (pure Rust) without running the git program, and
//! never writes to it. Only the repo's own config is read: the user's and the
//! system's git config are ignored, so the answer depends on the repo alone.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

/// Seconds since 1970-01-01 00:00:00 UTC.
pub type UnixTime = i64;

/// An open repo, ready to be asked questions.
pub struct Repo {
    repo: gix::Repository,
}

/// Why a question could not be answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitError {
    /// The folder is not a git repo, or the repo cannot be opened.
    Open { path: PathBuf, reason: String },
    /// A revision (branch, tag or commit id) could not be found.
    NoSuchRevision { revision: String, reason: String },
    /// The repo has no working folder (it is bare), so it has no uncommitted changes.
    NoWorkingFolder,
    /// The time range ends before it starts.
    BadRange,
    /// Reading from the repo failed.
    Read { reason: String },
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open { path, reason } => write!(f, "cannot open {}: {reason}", path.display()),
            Self::NoSuchRevision { revision, reason } => {
                write!(f, "no revision {revision}: {reason}")
            }
            Self::NoWorkingFolder => write!(f, "the repo has no working folder"),
            Self::BadRange => write!(f, "the time range ends before it starts"),
            Self::Read { reason } => write!(f, "cannot read the repo: {reason}"),
        }
    }
}

impl std::error::Error for GitError {}

/// A branch, local or remote-tracking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    /// Short name, e.g. `main` or `origin/main`.
    pub name: String,
    /// True for remote-tracking branches (`refs/remotes/...`).
    pub remote: bool,
    /// True for the branch that is checked out.
    pub checked_out: bool,
    /// The commit the branch points at, as a hex id.
    pub tip: String,
    /// The branch it pushes to and pulls from, e.g. `origin/main`, if set.
    pub upstream: Option<String>,
    /// Commits on this branch that the upstream does not have (unpushed work).
    pub ahead: Option<usize>,
    /// Commits on the upstream that this branch does not have.
    pub behind: Option<usize>,
}

/// Who made a commit, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub name: String,
    pub email: String,
    pub time: UnixTime,
    /// Their time zone, as minutes east of UTC.
    pub offset_minutes: i32,
}

/// One commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    /// Hex id.
    pub id: String,
    /// Hex ids of the parents (two or more for a merge).
    pub parents: Vec<String>,
    pub author: Signature,
    pub committer: Signature,
    /// First line of the message.
    pub summary: String,
    /// The whole message.
    pub message: String,
    /// The files the commit changed, compared with its first parent. Only filled in
    /// when asked for with [`CommitQuery::with_files`].
    pub files: Vec<FileChange>,
}

/// How a file changed in a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileChangeKind {
    Added,
    Modified,
    Removed,
}

/// One file changed by a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    /// Path inside the repo.
    pub path: PathBuf,
    pub kind: FileChangeKind,
    /// Lines added and removed; both 0 for binary files.
    pub lines_added: u64,
    pub lines_removed: u64,
}

/// Which commits to list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommitQuery {
    /// Where to start: a branch, tag or commit id. `None` means the checked-out commit.
    pub start: Option<String>,
    /// Only commits made at or after this time (commit time).
    pub since: Option<UnixTime>,
    /// Only commits made before this time (commit time).
    pub until: Option<UnixTime>,
    /// At most this many commits, newest first.
    pub limit: Option<usize>,
    /// Also list the files each commit changed (slower).
    pub with_files: bool,
}

/// What kind of uncommitted change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChangeKind {
    Added,
    Modified,
    Removed,
    Renamed,
    Copied,
    /// For example a file that became a link.
    TypeChanged,
    /// A file git does not track yet.
    Untracked,
    /// A file with merge conflicts.
    Conflict,
}

/// One uncommitted change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Path inside the repo.
    pub path: PathBuf,
    /// The old path, for renames and copies.
    pub from: Option<PathBuf>,
    pub kind: ChangeKind,
    /// True when the change is staged (in the index), false when it is only in the
    /// working folder. A file can appear twice: staged and changed again since.
    pub staged: bool,
}

/// Changes counted over one day, one file, or the whole repo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    pub commits: usize,
    /// Number of file changes (a file changed in 3 commits counts 3).
    pub files_changed: usize,
    pub lines_added: u64,
    pub lines_removed: u64,
}

/// Changes over a time range, per day, per file and for the whole repo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    /// The repo folder.
    pub repo: PathBuf,
    /// Per day (`YYYY-MM-DD`, in the committer's own time zone), oldest first.
    pub per_day: Vec<(String, Counts)>,
    /// Per file, by path.
    pub per_file: Vec<(PathBuf, Counts)>,
    /// The whole repo.
    pub total: Counts,
}

/// Opens the repo in `folder` (its working folder, its `.git` folder, or a bare repo).
/// It does not search parent folders.
pub fn open(folder: &Path) -> Result<Repo, GitError> {
    let options = gix::open::Options::isolated();
    gix::open_opts(folder, options)
        .map(|repo| Repo { repo })
        .map_err(|e| GitError::Open {
            path: folder.to_path_buf(),
            reason: e.to_string(),
        })
}

impl Repo {
    /// The repo's working folder, or its git folder when it is bare.
    pub fn folder(&self) -> &Path {
        self.repo.workdir().unwrap_or_else(|| self.repo.git_dir())
    }

    /// Every local and remote-tracking branch, local ones first, each sorted by name.
    pub fn branches(&self) -> Result<Vec<Branch>, GitError> {
        let head = self.repo.head_name().map_err(read_err)?;
        let platform = self.repo.references().map_err(read_err)?;
        let mut branches = Vec::new();
        for (remote, iter) in [
            (false, platform.local_branches().map_err(read_err)?),
            (true, platform.remote_branches().map_err(read_err)?),
        ] {
            for reference in iter {
                let mut reference = reference.map_err(read_err)?;
                // A remote's `HEAD` is a pointer to one of its branches, not a branch.
                if remote && reference.name().as_bstr().ends_with(b"/HEAD") {
                    continue;
                }
                let full = reference.name().to_owned();
                let Ok(tip) = reference.peel_to_id() else {
                    continue; // points at nothing (a broken or unborn branch)
                };
                let tip = tip.detach();
                let mut branch = Branch {
                    name: full.shorten().to_string(),
                    remote,
                    checked_out: head.as_ref() == Some(&full),
                    tip: tip.to_string(),
                    upstream: None,
                    ahead: None,
                    behind: None,
                };
                if !remote {
                    self.fill_upstream(&mut branch, full.as_ref(), tip)?;
                }
                branches.push(branch);
            }
        }
        Ok(branches)
    }

    fn fill_upstream(
        &self,
        branch: &mut Branch,
        name: &gix::refs::FullNameRef,
        tip: gix::ObjectId,
    ) -> Result<(), GitError> {
        let Some(Ok(upstream)) = self
            .repo
            .branch_remote_tracking_ref_name(name, gix::remote::Direction::Fetch)
        else {
            return Ok(());
        };
        branch.upstream = Some(upstream.shorten().to_string());
        let Some(mut up_ref) = self
            .repo
            .try_find_reference(upstream.as_ref())
            .map_err(read_err)?
        else {
            return Ok(()); // set, but never fetched
        };
        let up_tip = up_ref.peel_to_id().map_err(read_err)?.detach();
        branch.ahead = Some(self.count_only_in(tip, up_tip)?);
        branch.behind = Some(self.count_only_in(up_tip, tip)?);
        Ok(())
    }

    /// Commits reachable from the query's start, newest first (by commit time).
    pub fn commits(&self, query: &CommitQuery) -> Result<Vec<Commit>, GitError> {
        if let (Some(since), Some(until)) = (query.since, query.until)
            && until < since
        {
            return Err(GitError::BadRange);
        }
        let Some(start) = self.start(query.start.as_deref())? else {
            return Ok(Vec::new()); // nothing committed yet
        };
        let sorting = match query.since {
            Some(seconds) => gix::revision::walk::Sorting::ByCommitTimeCutoff {
                order: gix::revision::walk::CommitTimeOrder::NewestFirst,
                seconds,
            },
            None => gix::revision::walk::Sorting::ByCommitTime(
                gix::revision::walk::CommitTimeOrder::NewestFirst,
            ),
        };
        let walk = self
            .repo
            .rev_walk([start])
            .sorting(sorting)
            .all()
            .map_err(read_err)?;
        let mut commits = Vec::new();
        for info in walk {
            if query.limit.is_some_and(|limit| commits.len() >= limit) {
                break;
            }
            let commit = info.map_err(read_err)?.object().map_err(read_err)?;
            let committer = signature(commit.committer().map_err(read_err)?)?;
            if query.since.is_some_and(|s| committer.time < s)
                || query.until.is_some_and(|u| committer.time >= u)
            {
                continue;
            }
            let message = commit.message_raw().map_err(read_err)?.to_string();
            let summary = commit.message().map_err(read_err)?.summary().to_string();
            commits.push(Commit {
                id: commit.id.to_string(),
                parents: commit.parent_ids().map(|p| p.to_string()).collect(),
                author: signature(commit.author().map_err(read_err)?)?,
                committer,
                summary,
                message,
                files: if query.with_files {
                    self.file_changes(&commit)?
                } else {
                    Vec::new()
                },
            });
        }
        Ok(commits)
    }

    /// The commit to start from, or `None` when the repo has no commits yet.
    fn start(&self, start: Option<&str>) -> Result<Option<gix::ObjectId>, GitError> {
        match start {
            Some(revision) => self
                .repo
                .rev_parse_single(revision)
                .map(|id| Some(id.detach()))
                .map_err(|e| GitError::NoSuchRevision {
                    revision: revision.to_string(),
                    reason: e.to_string(),
                }),
            None => {
                let head = self.repo.head().map_err(read_err)?;
                if head.is_unborn() {
                    return Ok(None);
                }
                self.repo
                    .head_id()
                    .map(|id| Some(id.detach()))
                    .map_err(read_err)
            }
        }
    }

    /// The files `commit` changed compared with its first parent.
    fn file_changes(&self, commit: &gix::Commit<'_>) -> Result<Vec<FileChange>, GitError> {
        use gix::object::tree::diff::Change as TreeChange;

        let tree = commit.tree().map_err(read_err)?;
        let parent_tree = match commit.parent_ids().next() {
            Some(parent) => match self.repo.try_find_object(parent).map_err(read_err)? {
                Some(object) => object.into_commit().tree().map_err(read_err)?,
                // A shallow clone's oldest commit has a parent that was never fetched,
                // so what it changed cannot be known.
                None => return Ok(Vec::new()),
            },
            None => self.repo.empty_tree(),
        };
        let mut cache = self
            .repo
            .diff_resource_cache_for_tree_diff()
            .map_err(read_err)?;
        let mut files = Vec::new();
        parent_tree
            .changes()
            .map_err(read_err)?
            .options(|o| {
                o.track_rewrites(None);
            })
            .for_each_to_obtain_tree(&tree, |change| {
                if change.entry_mode().is_tree() {
                    return Ok(std::ops::ControlFlow::Continue(()));
                }
                let kind = match change {
                    TreeChange::Addition { .. } => FileChangeKind::Added,
                    TreeChange::Deletion { .. } => FileChangeKind::Removed,
                    TreeChange::Modification { .. } | TreeChange::Rewrite { .. } => {
                        FileChangeKind::Modified
                    }
                };
                // Binary files and unreadable blobs count no lines.
                let counts = change
                    .diff(&mut cache)
                    .ok()
                    .and_then(|mut platform| platform.line_counts().ok())
                    .flatten();
                files.push(FileChange {
                    path: repo_path(change.location()),
                    kind,
                    lines_added: counts.map_or(0, |c| u64::from(c.insertions)),
                    lines_removed: counts.map_or(0, |c| u64::from(c.removals)),
                });
                cache.clear_resource_cache_keep_allocation();
                Ok(std::ops::ControlFlow::Continue(()))
            })
            .map_err(read_err)?;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    /// Uncommitted changes: staged ones (index against the checked-out commit) first,
    /// then ones only in the working folder, each sorted by path. Untracked files are
    /// listed one by one; ignored files are left out.
    pub fn changes(&self) -> Result<Vec<Change>, GitError> {
        use gix::diff::index::ChangeRef;
        use gix::status::index_worktree::iter::Summary;

        if self.repo.workdir().is_none() {
            return Err(GitError::NoWorkingFolder);
        }
        let iter = self
            .repo
            .status(gix::progress::Discard)
            .map_err(read_err)?
            .untracked_files(gix::status::UntrackedFiles::Files)
            .into_iter(Vec::<gix::bstr::BString>::new())
            .map_err(read_err)?;
        let (mut staged, mut unstaged) = (Vec::new(), Vec::new());
        for item in iter {
            match item.map_err(read_err)? {
                gix::status::Item::TreeIndex(change) => {
                    let (kind, from) = match &change {
                        ChangeRef::Addition { .. } => (ChangeKind::Added, None),
                        ChangeRef::Deletion { .. } => (ChangeKind::Removed, None),
                        ChangeRef::Modification { .. } => (ChangeKind::Modified, None),
                        ChangeRef::Rewrite {
                            source_location,
                            copy,
                            ..
                        } => (
                            if *copy {
                                ChangeKind::Copied
                            } else {
                                ChangeKind::Renamed
                            },
                            Some(repo_path(source_location.as_ref())),
                        ),
                    };
                    staged.push(Change {
                        path: repo_path(change.location()),
                        from,
                        kind,
                        staged: true,
                    });
                }
                gix::status::Item::IndexWorktree(item) => {
                    // No summary: only a note that the index's file times are stale.
                    let Some(summary) = item.summary() else {
                        continue;
                    };
                    let kind = match summary {
                        Summary::Added => ChangeKind::Untracked,
                        Summary::IntentToAdd => ChangeKind::Added,
                        Summary::Removed => ChangeKind::Removed,
                        Summary::Modified => ChangeKind::Modified,
                        Summary::TypeChange => ChangeKind::TypeChanged,
                        Summary::Renamed => ChangeKind::Renamed,
                        Summary::Copied => ChangeKind::Copied,
                        Summary::Conflict => ChangeKind::Conflict,
                    };
                    let from = match &item {
                        gix::status::index_worktree::Item::Rewrite { source, .. } => {
                            Some(repo_path(source.rela_path()))
                        }
                        _ => None,
                    };
                    unstaged.push(Change {
                        path: repo_path(item.rela_path()),
                        from,
                        kind,
                        staged: false,
                    });
                }
            }
        }
        staged.sort_by(|a, b| a.path.cmp(&b.path));
        unstaged.sort_by(|a, b| a.path.cmp(&b.path));
        staged.append(&mut unstaged);
        Ok(staged)
    }

    /// Counts the changes of the commits made in `since..until` (commit time; `None`
    /// means open-ended), reachable from the checked-out commit, per day, per file and
    /// for the whole repo. Merge commits count as commits but add no file changes, so
    /// the work they bring in is not counted twice.
    pub fn summary(
        &self,
        since: Option<UnixTime>,
        until: Option<UnixTime>,
    ) -> Result<Summary, GitError> {
        let commits = self.commits(&CommitQuery {
            since,
            until,
            with_files: true,
            ..CommitQuery::default()
        })?;
        let mut per_day: BTreeMap<String, Counts> = BTreeMap::new();
        let mut per_file: BTreeMap<PathBuf, Counts> = BTreeMap::new();
        let mut total = Counts::default();
        for commit in commits {
            let merge = commit.parents.len() > 1;
            let files = if merge { Vec::new() } else { commit.files };
            let day = day_of(commit.committer.time, commit.committer.offset_minutes);
            for counts in [per_day.entry(day).or_default(), &mut total] {
                counts.commits += 1;
                for file in &files {
                    counts.files_changed += 1;
                    counts.lines_added += file.lines_added;
                    counts.lines_removed += file.lines_removed;
                }
            }
            for file in files {
                let counts = per_file.entry(file.path).or_default();
                counts.commits += 1;
                counts.files_changed += 1;
                counts.lines_added += file.lines_added;
                counts.lines_removed += file.lines_removed;
            }
        }
        Ok(Summary {
            repo: self.folder().to_path_buf(),
            per_day: per_day.into_iter().collect(),
            per_file: per_file.into_iter().collect(),
            total,
        })
    }

    /// Commits reachable from `from` but not from `not`.
    fn count_only_in(&self, from: gix::ObjectId, not: gix::ObjectId) -> Result<usize, GitError> {
        let walk = self
            .repo
            .rev_walk([from])
            .with_hidden([not])
            .all()
            .map_err(read_err)?;
        let mut n = 0;
        for info in walk {
            info.map_err(read_err)?;
            n += 1;
        }
        Ok(n)
    }
}

fn signature(sig: gix::actor::SignatureRef<'_>) -> Result<Signature, GitError> {
    let time = sig.time().map_err(read_err)?;
    Ok(Signature {
        name: sig.name.to_string(),
        email: sig.email.to_string(),
        time: time.seconds,
        offset_minutes: time.offset / 60,
    })
}

/// The date (`YYYY-MM-DD`) of `time` in a time zone `offset_minutes` east of UTC.
fn day_of(time: UnixTime, offset_minutes: i32) -> String {
    let local = time + i64::from(offset_minutes) * 60;
    // Howard Hinnant's civil-from-days algorithm.
    let z = local.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// A path inside the repo, as git stores it, made into a path.
fn repo_path(path: &gix::bstr::BStr) -> PathBuf {
    gix::path::from_bstr(path)
        .map(std::borrow::Cow::into_owned)
        .unwrap_or_else(|_| PathBuf::from(path.to_string()))
}

fn read_err(e: impl fmt::Display) -> GitError {
    GitError::Read {
        reason: e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A temp folder, removed when dropped.
    pub(crate) struct TempDir(pub PathBuf);

    impl TempDir {
        pub fn new() -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "git-reader-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("make temp dir");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Runs the git program to build a test repo. Only tests do this: the crate itself
    /// never runs git. Every outside config is shut out so the real home folder is
    /// never read.
    pub(crate) fn git(dir: &Path, args: &[&str], time: i64) {
        let date = format!("@{time} +0000");
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@example.invalid")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.invalid")
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A new repo on branch `main` in a temp folder.
    pub(crate) fn new_repo() -> TempDir {
        let tmp = TempDir::new();
        git(&tmp.0, &["init", "-q", "-b", "main"], 0);
        tmp
    }

    #[test]
    fn opens_a_repo_and_refuses_other_folders() {
        let tmp = new_repo();
        let repo = open(&tmp.0).unwrap();
        assert_eq!(
            fs::canonicalize(repo.folder()).unwrap(),
            fs::canonicalize(&tmp.0).unwrap()
        );
        let plain = TempDir::new();
        assert!(matches!(open(&plain.0), Err(GitError::Open { .. })));
        assert!(matches!(
            open(&plain.0.join("missing")),
            Err(GitError::Open { .. })
        ));
    }

    /// Writes `text` to `file` in `dir` and commits it at `time`.
    pub(crate) fn commit_file(dir: &Path, file: &str, text: &str, msg: &str, time: i64) {
        let path = dir.join(file);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
        git(dir, &["add", "-A"], time);
        git(dir, &["commit", "-q", "-m", msg], time);
    }

    #[test]
    fn lists_branches_with_upstream_and_unpushed_work() {
        let origin = new_repo();
        commit_file(&origin.0, "a.txt", "a\n", "first", 1_000);
        commit_file(&origin.0, "a.txt", "a\nb\n", "second", 2_000);

        let work = TempDir::new();
        let origin_path = origin.0.to_str().unwrap();
        git(&work.0, &["clone", "-q", origin_path, "."], 3_000);
        git(&work.0, &["checkout", "-q", "-b", "side"], 3_000);
        commit_file(&work.0, "b.txt", "b\n", "on side", 3_000);
        git(&work.0, &["checkout", "-q", "main"], 3_000);
        git(&work.0, &["reset", "-q", "--hard", "HEAD~1"], 3_000);
        commit_file(&work.0, "c.txt", "c\n", "unpushed 1", 4_000);
        commit_file(&work.0, "c.txt", "c\nd\n", "unpushed 2", 5_000);

        let branches = open(&work.0).unwrap().branches().unwrap();
        let names: Vec<&str> = branches.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["main", "side", "origin/main"]);

        let main = &branches[0];
        assert!(main.checked_out && !main.remote);
        assert_eq!(main.upstream.as_deref(), Some("origin/main"));
        assert_eq!((main.ahead, main.behind), (Some(2), Some(1)));

        let side = &branches[1];
        assert!(!side.checked_out);
        assert_eq!((side.upstream.as_ref(), side.ahead), (None, None));

        let remote = &branches[2];
        assert!(remote.remote);
        assert_eq!(remote.tip.len(), 40);
    }

    #[test]
    fn a_new_repo_has_no_branches() {
        let tmp = new_repo();
        assert!(open(&tmp.0).unwrap().branches().unwrap().is_empty());
    }

    /// Three commits: day 1 adds a.txt and bin.dat, day 1 edits a.txt, day 2 removes
    /// bin.dat and adds dir/b.txt.
    pub(crate) fn history() -> TempDir {
        let tmp = new_repo();
        let d = &tmp.0;
        fs::write(d.join("bin.dat"), [0u8, 1, 2, 0, 3]).unwrap();
        commit_file(
            d,
            "a.txt",
            "one\ntwo\n",
            "add a\n\nlonger text",
            86_400 + 10,
        );
        commit_file(d, "a.txt", "one\n2\nthree\n", "edit a", 86_400 + 20);
        fs::remove_file(d.join("bin.dat")).unwrap();
        commit_file(d, "dir/b.txt", "b\n", "add b, drop bin", 2 * 86_400 + 30);
        tmp
    }

    #[test]
    fn lists_commits_newest_first_with_files() {
        let tmp = history();
        let repo = open(&tmp.0).unwrap();
        let all = repo
            .commits(&CommitQuery {
                with_files: true,
                ..CommitQuery::default()
            })
            .unwrap();
        let summaries: Vec<&str> = all.iter().map(|c| c.summary.as_str()).collect();
        assert_eq!(summaries, ["add b, drop bin", "edit a", "add a"]);

        let first = &all[2];
        assert!(first.parents.is_empty());
        assert_eq!(first.message, "add a\n\nlonger text\n");
        assert_eq!(first.author.name, "Tester");
        assert_eq!(first.author.time, 86_400 + 10);
        assert_eq!(
            first.files,
            vec![
                FileChange {
                    path: "a.txt".into(),
                    kind: FileChangeKind::Added,
                    lines_added: 2,
                    lines_removed: 0,
                },
                FileChange {
                    path: "bin.dat".into(),
                    kind: FileChangeKind::Added,
                    lines_added: 0,
                    lines_removed: 0,
                },
            ]
        );
        assert_eq!(all[1].parents, vec![first.id.clone()]);
        assert_eq!(
            (all[1].files[0].lines_added, all[1].files[0].lines_removed),
            (2, 1)
        );
        let kinds: Vec<_> = all[0]
            .files
            .iter()
            .map(|f| (f.path.clone(), f.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                (PathBuf::from("bin.dat"), FileChangeKind::Removed),
                (PathBuf::from("dir/b.txt"), FileChangeKind::Added),
            ]
        );
    }

    #[test]
    fn filters_commits_by_time_start_and_limit() {
        let tmp = history();
        let repo = open(&tmp.0).unwrap();
        let ask = |q: CommitQuery| -> Vec<String> {
            repo.commits(&q)
                .unwrap()
                .into_iter()
                .map(|c| c.summary)
                .collect()
        };
        assert_eq!(
            ask(CommitQuery {
                since: Some(86_400 + 15),
                ..Default::default()
            }),
            ["add b, drop bin", "edit a"]
        );
        assert_eq!(
            ask(CommitQuery {
                until: Some(86_400 + 20),
                ..Default::default()
            }),
            ["add a"]
        );
        assert_eq!(
            ask(CommitQuery {
                limit: Some(1),
                ..Default::default()
            }),
            ["add b, drop bin"]
        );
        assert_eq!(
            ask(CommitQuery {
                start: Some("HEAD~1".into()),
                ..Default::default()
            }),
            ["edit a", "add a"]
        );
        assert!(matches!(
            repo.commits(&CommitQuery {
                start: Some("no-such-branch".into()),
                ..Default::default()
            }),
            Err(GitError::NoSuchRevision { .. })
        ));
        assert_eq!(
            repo.commits(&CommitQuery {
                since: Some(10),
                until: Some(5),
                ..Default::default()
            }),
            Err(GitError::BadRange)
        );
    }

    #[test]
    fn lists_uncommitted_changes() {
        let tmp = history();
        let d = &tmp.0;
        let repo = open(d).unwrap();
        assert!(repo.changes().unwrap().is_empty());

        fs::write(d.join("staged.txt"), "s\n").unwrap();
        git(d, &["add", "staged.txt"], 0);
        fs::write(d.join("a.txt"), "changed\n").unwrap();
        fs::remove_file(d.join("dir/b.txt")).unwrap();
        fs::write(d.join("new.txt"), "n\n").unwrap();
        fs::write(d.join(".gitignore"), "*.log\n").unwrap();
        fs::write(d.join("skip.log"), "ignored\n").unwrap();

        let changes: Vec<_> = repo
            .changes()
            .unwrap()
            .into_iter()
            .map(|c| (c.path.to_string_lossy().into_owned(), c.kind, c.staged))
            .collect();
        let expect = |p: &str, k, s| (p.to_string(), k, s);
        assert_eq!(
            changes,
            [
                expect("staged.txt", ChangeKind::Added, true),
                expect(".gitignore", ChangeKind::Untracked, false),
                expect("a.txt", ChangeKind::Modified, false),
                expect("dir/b.txt", ChangeKind::Removed, false),
                expect("new.txt", ChangeKind::Untracked, false),
            ]
        );
    }

    #[test]
    fn lists_staged_renames_and_works_before_the_first_commit() {
        let tmp = new_repo();
        let d = &tmp.0;
        fs::write(d.join("first.txt"), "x\n").unwrap();
        git(d, &["add", "first.txt"], 0);
        let repo = open(d).unwrap();
        let changes = repo.changes().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(
            (changes[0].kind, changes[0].staged),
            (ChangeKind::Added, true)
        );

        git(d, &["commit", "-q", "-m", "first"], 100);
        git(d, &["mv", "first.txt", "second.txt"], 100);
        let changes = open(d).unwrap().changes().unwrap();
        assert_eq!(
            changes,
            [Change {
                path: "second.txt".into(),
                from: Some("first.txt".into()),
                kind: ChangeKind::Renamed,
                staged: true,
            }]
        );
    }

    #[test]
    fn a_bare_repo_has_no_working_folder() {
        let tmp = TempDir::new();
        git(&tmp.0, &["init", "-q", "--bare"], 0);
        assert_eq!(
            open(&tmp.0).unwrap().changes(),
            Err(GitError::NoWorkingFolder)
        );
    }

    #[test]
    fn a_new_repo_has_no_commits() {
        let tmp = new_repo();
        let repo = open(&tmp.0).unwrap();
        assert!(repo.commits(&CommitQuery::default()).unwrap().is_empty());
    }

    fn counts(commits: usize, files_changed: usize, added: u64, removed: u64) -> Counts {
        Counts {
            commits,
            files_changed,
            lines_added: added,
            lines_removed: removed,
        }
    }

    #[test]
    fn summarises_per_day_per_file_and_total() {
        let tmp = history();
        let repo = open(&tmp.0).unwrap();
        let s = repo.summary(None, None).unwrap();
        assert_eq!(
            s.per_day,
            [
                ("1970-01-02".to_string(), counts(2, 3, 4, 1)),
                ("1970-01-03".to_string(), counts(1, 2, 1, 0)),
            ]
        );
        assert_eq!(
            s.per_file,
            [
                (PathBuf::from("a.txt"), counts(2, 2, 4, 1)),
                (PathBuf::from("bin.dat"), counts(2, 2, 0, 0)),
                (PathBuf::from("dir/b.txt"), counts(1, 1, 1, 0)),
            ]
        );
        assert_eq!(s.total, counts(3, 5, 5, 1));

        let later = repo.summary(Some(2 * 86_400), None).unwrap();
        assert_eq!(later.total, counts(1, 2, 1, 0));
        assert_eq!(later.per_day.len(), 1);
        assert_eq!(repo.summary(Some(5), Some(1)), Err(GitError::BadRange));
    }

    #[test]
    fn merges_are_not_counted_twice() {
        let tmp = new_repo();
        let d = &tmp.0;
        commit_file(d, "a.txt", "a\n", "base", 100);
        git(d, &["checkout", "-q", "-b", "side"], 100);
        commit_file(d, "b.txt", "b\n", "side work", 200);
        git(d, &["checkout", "-q", "main"], 200);
        commit_file(d, "c.txt", "c\n", "main work", 300);
        git(d, &["merge", "-q", "--no-ff", "-m", "merge", "side"], 400);
        let s = open(d).unwrap().summary(None, None).unwrap();
        assert_eq!(s.total, counts(4, 3, 3, 0));
    }

    #[test]
    fn days_follow_the_committers_time_zone() {
        assert_eq!(day_of(0, 0), "1970-01-01");
        assert_eq!(day_of(0, -60), "1969-12-31");
        assert_eq!(day_of(1_709_647_629, 0), "2024-03-05");
        assert_eq!(day_of(1_709_164_800, 0), "2024-02-29");
        assert_eq!(day_of(1_709_164_799, 60), "2024-02-29");
    }

    #[test]
    fn a_shallow_clone_gives_no_files_for_its_oldest_commit() {
        let origin = history();
        let work = TempDir::new();
        let url = format!("file://{}", origin.0.display());
        git(&work.0, &["clone", "-q", "--depth", "2", &url, "."], 0);
        let repo = open(&work.0).unwrap();
        let commits = repo
            .commits(&CommitQuery {
                with_files: true,
                ..CommitQuery::default()
            })
            .unwrap();
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].files.len(), 2);
        assert!(commits[1].files.is_empty());
        assert_eq!(repo.summary(None, None).unwrap().total, counts(2, 2, 1, 0));
    }
}
