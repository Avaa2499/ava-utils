use super::*;
use au_core::TestCtx;
use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A temp folder, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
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
fn git(dir: &Path, args: &[&str], time: i64) {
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
fn new_repo() -> TempDir {
    let tmp = TempDir::new();
    git(&tmp.0, &["init", "-q", "-b", "main"], 0);
    tmp
}

/// Writes `text` to `file` in `dir` and commits it at `time`.
fn commit_file(dir: &Path, file: &str, text: &str, msg: &str, time: i64) {
    let path = dir.join(file);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, text).unwrap();
    git(dir, &["add", "-A"], time);
    git(dir, &["commit", "-q", "-m", msg], time);
}

/// Three commits: day 1 adds a.txt and bin.dat, day 1 edits a.txt, day 2 removes
/// bin.dat and adds dir/b.txt.
fn history() -> TempDir {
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

/// A test context whose data folder lives (and dies) with `scratch`.
fn test_ctx(scratch: &TempDir) -> TestCtx<Response> {
    TestCtx::new(scratch.0.join("data"))
}

/// Runs `request` with a fresh test context.
fn ask(request: Request) -> Result<Response, Error> {
    let scratch = TempDir::new();
    run(request, &mut test_ctx(&scratch))
}

fn commits_req(repo: &Path) -> Request {
    Request::Commits {
        repo: repo.to_path_buf(),
        start: None,
        since: None,
        until: None,
        limit: None,
        with_files: false,
    }
}

fn commits(request: Request) -> Vec<Commit> {
    match ask(request).unwrap() {
        Response::Commits(c) => c,
        other => panic!("expected commits, got {other:?}"),
    }
}

fn branches(repo: &Path) -> Vec<Branch> {
    match ask(Request::Branches {
        repo: repo.to_path_buf(),
    })
    .unwrap()
    {
        Response::Branches(b) => b,
        other => panic!("expected branches, got {other:?}"),
    }
}

fn changes(repo: &Path) -> Vec<Change> {
    match ask(Request::Changes {
        repo: repo.to_path_buf(),
    })
    .unwrap()
    {
        Response::Changes(c) => c,
        other => panic!("expected changes, got {other:?}"),
    }
}

fn summary_req(repo: &Path, since: Option<i64>, until: Option<i64>) -> Request {
    Request::Summary {
        repo: repo.to_path_buf(),
        since,
        until,
    }
}

fn summary(repo: &Path, since: Option<i64>, until: Option<i64>) -> Summary {
    match ask(summary_req(repo, since, until)).unwrap() {
        Response::Summary(s) => s,
        other => panic!("expected a summary, got {other:?}"),
    }
}

fn counts(commits: u64, files_changed: u64, added: u64, removed: u64) -> Counts {
    Counts {
        commits,
        files_changed,
        lines_added: added,
        lines_removed: removed,
    }
}

#[test]
fn opens_a_repo_and_refuses_other_folders() {
    let tmp = new_repo();
    commit_file(&tmp.0, "a.txt", "a\n", "first", 100);
    assert_eq!(
        fs::canonicalize(summary(&tmp.0, None, None).repo).unwrap(),
        fs::canonicalize(&tmp.0).unwrap()
    );
    let plain = TempDir::new();
    for folder in [plain.0.clone(), plain.0.join("missing")] {
        assert!(matches!(
            ask(Request::Branches { repo: folder }),
            Err(Error::Open { .. })
        ));
    }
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

    let branches = branches(&work.0);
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
    assert!(branches(&tmp.0).is_empty());
}

#[test]
fn lists_commits_newest_first_with_files() {
    let tmp = history();
    let all = commits(Request::Commits {
        repo: tmp.0.clone(),
        start: None,
        since: None,
        until: None,
        limit: None,
        with_files: true,
    });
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
    let base = || commits_req(&tmp.0);
    let with = |edit: &dyn Fn(&mut Request)| -> Request {
        let mut r = base();
        edit(&mut r);
        r
    };
    let names = |r: Request| -> Vec<String> { commits(r).into_iter().map(|c| c.summary).collect() };
    assert_eq!(
        names(with(&|r| if let Request::Commits { since, .. } = r {
            *since = Some(86_400 + 15)
        })),
        ["add b, drop bin", "edit a"]
    );
    assert_eq!(
        names(with(&|r| if let Request::Commits { until, .. } = r {
            *until = Some(86_400 + 20)
        })),
        ["add a"]
    );
    assert_eq!(
        names(with(&|r| if let Request::Commits { limit, .. } = r {
            *limit = Some(1)
        })),
        ["add b, drop bin"]
    );
    assert_eq!(
        names(with(&|r| if let Request::Commits { start, .. } = r {
            *start = Some("HEAD~1".into())
        })),
        ["edit a", "add a"]
    );
    assert!(matches!(
        ask(with(&|r| if let Request::Commits { start, .. } = r {
            *start = Some("no-such-branch".into())
        })),
        Err(Error::NoSuchRevision { .. })
    ));
    assert_eq!(
        ask(with(
            &|r| if let Request::Commits { since, until, .. } = r {
                *since = Some(10);
                *until = Some(5);
            }
        )),
        Err(Error::BadRange)
    );
}

#[test]
fn reports_progress_per_commit() {
    let tmp = history();
    let scratch = TempDir::new();
    let mut ctx = test_ctx(&scratch);
    run(commits_req(&tmp.0), &mut ctx).unwrap();
    assert!(ctx.progress_calls >= 3, "{}", ctx.progress_calls);
}

#[test]
fn lists_uncommitted_changes() {
    let tmp = history();
    let d = &tmp.0;
    assert!(changes(d).is_empty());

    fs::write(d.join("staged.txt"), "s\n").unwrap();
    git(d, &["add", "staged.txt"], 0);
    fs::write(d.join("a.txt"), "changed\n").unwrap();
    fs::remove_file(d.join("dir/b.txt")).unwrap();
    fs::write(d.join("new.txt"), "n\n").unwrap();
    fs::write(d.join(".gitignore"), "*.log\n").unwrap();
    fs::write(d.join("skip.log"), "ignored\n").unwrap();

    let changes: Vec<_> = changes(d)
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
fn the_untracked_setting_is_obeyed() {
    let tmp = history();
    let d = &tmp.0;
    fs::create_dir_all(d.join("newdir")).unwrap();
    fs::write(d.join("newdir/x.txt"), "x\n").unwrap();
    fs::write(d.join("newdir/y.txt"), "y\n").unwrap();
    let with = |value: &str| {
        let scratch = TempDir::new();
        let mut ctx = test_ctx(&scratch).with_setting("untracked", value);
        run(Request::Changes { repo: d.clone() }, &mut ctx)
    };
    let paths = |r: Result<Response, Error>| match r.unwrap() {
        Response::Changes(c) => c
            .into_iter()
            .map(|c| c.path.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
        other => panic!("expected changes, got {other:?}"),
    };
    assert_eq!(paths(with("files")), ["newdir/x.txt", "newdir/y.txt"]);
    assert_eq!(paths(with("folders")), ["newdir"]);
    assert!(paths(with("none")).is_empty());
    assert_eq!(
        with("sometimes"),
        Err(Error::BadSetting {
            name: "untracked".into(),
            value: "sometimes".into()
        })
    );
}

#[test]
fn lists_staged_renames_and_works_before_the_first_commit() {
    let tmp = new_repo();
    let d = &tmp.0;
    fs::write(d.join("first.txt"), "x\n").unwrap();
    git(d, &["add", "first.txt"], 0);
    let found = changes(d);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].kind, found[0].staged), (ChangeKind::Added, true));

    git(d, &["commit", "-q", "-m", "first"], 100);
    git(d, &["mv", "first.txt", "second.txt"], 100);
    assert_eq!(
        changes(d),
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
        ask(Request::Changes {
            repo: tmp.0.clone()
        }),
        Err(Error::NoWorkingFolder)
    );
}

#[test]
fn a_new_repo_has_no_commits() {
    let tmp = new_repo();
    assert!(commits(commits_req(&tmp.0)).is_empty());
}

#[test]
fn summarises_per_day_per_file_and_total() {
    let tmp = history();
    let s = summary(&tmp.0, None, None);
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

    let later = summary(&tmp.0, Some(2 * 86_400), None);
    assert_eq!(later.total, counts(1, 2, 1, 0));
    assert_eq!(later.per_day.len(), 1);
    assert_eq!(
        ask(summary_req(&tmp.0, Some(5), Some(1))),
        Err(Error::BadRange)
    );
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
    assert_eq!(summary(d, None, None).total, counts(4, 3, 3, 0));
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
    let scratch = TempDir::new();
    let mut ctx = test_ctx(&scratch);
    let request = Request::Commits {
        repo: work.0.clone(),
        start: None,
        since: None,
        until: None,
        limit: None,
        with_files: true,
    };
    let Response::Commits(commits) = run(request, &mut ctx).unwrap() else {
        panic!("expected commits");
    };
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].files.len(), 2);
    assert!(commits[1].files.is_empty());
    assert!(ctx.logs.iter().any(|l| l.message.contains("shallow clone")));
    assert_eq!(summary(&work.0, None, None).total, counts(2, 2, 1, 0));
}
