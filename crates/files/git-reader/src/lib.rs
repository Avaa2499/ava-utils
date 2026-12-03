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
        let Some(mut up_ref) = self.repo.try_find_reference(upstream.as_ref()).map_err(read_err)?
        else {
            return Ok(()); // set, but never fetched
        };
        let up_tip = up_ref.peel_to_id().map_err(read_err)?.detach();
        branch.ahead = Some(self.count_only_in(tip, up_tip)?);
        branch.behind = Some(self.count_only_in(up_tip, tip)?);
        Ok(())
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
}
