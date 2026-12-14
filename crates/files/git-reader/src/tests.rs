use super::*;
use au_core::TestCtx;
use gix::{
    ObjectId,
    actor::Signature,
    objs::tree::{Entry, EntryKind},
};
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture {
    root: PathBuf,
    repo: gix::Repository,
    ctx: TestCtx<Response>,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("au-git-reader-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => break path,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create fixture: {error}"),
            }
        };
        let repo = gix::init(root.join("repo")).unwrap();
        fs::write(repo.git_dir().join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let ctx = TestCtx::new(root.join("data"));
        Self { root, repo, ctx }
    }

    fn path(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn tree(&self, files: &[(&str, &str)]) -> ObjectId {
        let entries = files
            .iter()
            .map(|(path, contents)| Entry {
                mode: EntryKind::Blob.into(),
                filename: (*path).into(),
                oid: self.repo.write_blob(contents).unwrap().detach(),
            })
            .collect();
        self.repo
            .write_object(gix::objs::Tree { entries })
            .unwrap()
            .detach()
    }

    fn commit(
        &self,
        reference: &str,
        tree: ObjectId,
        parents: &[ObjectId],
        seconds: i64,
    ) -> ObjectId {
        let actor = Signature {
            name: "Reader Test".into(),
            email: "local@example.invalid".into(),
            time: gix::date::Time::new(seconds, 0),
        };
        let mut time = Vec::new();
        actor.time.write_to(&mut time).unwrap();
        let signature = gix::actor::SignatureRef {
            name: actor.name.as_ref(),
            email: actor.email.as_ref(),
            time: std::str::from_utf8(&time).unwrap(),
        };
        self.repo
            .commit_as(
                signature,
                signature,
                reference,
                format!("At {seconds}"),
                tree,
                parents.iter().copied(),
            )
            .unwrap()
            .detach()
    }

    fn index(&self, tree: ObjectId) {
        self.repo
            .index_from_tree(&tree)
            .unwrap()
            .write_to(
                fs::File::create(self.repo.index_path()).unwrap(),
                Default::default(),
            )
            .unwrap();
    }

    fn config(&self, content: &str) {
        use std::io::Write;
        fs::OpenOptions::new()
            .append(true)
            .open(self.repo.git_dir().join("config"))
            .unwrap()
            .write_all(content.as_bytes())
            .unwrap();
    }

    fn changes(&mut self) -> Response {
        run(Request::Changes { repo: self.path() }, &mut self.ctx).unwrap()
    }

    fn branches(&mut self) -> Response {
        run(Request::Branches { repo: self.path() }, &mut self.ctx).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

fn commits(repo: PathBuf) -> Request {
    Request::Commits {
        repo,
        start: None,
        since: None,
        until: None,
        limit: None,
        files: false,
    }
}

#[test]
fn commits_sort_by_time_and_list_changed_files() {
    let mut fixture = Fixture::new();
    let root = fixture.commit("HEAD", fixture.tree(&[("a", "one")]), &[], 30);
    let child = fixture.commit(
        "HEAD",
        fixture.tree(&[("a", "two"), ("b", "x")]),
        &[root],
        20,
    );
    fs::write(fixture.repo.index_path(), b"broken index").unwrap();
    let response = run(
        Request::Commits {
            repo: fixture.path(),
            start: None,
            since: None,
            until: None,
            limit: Some(2),
            files: true,
        },
        &mut fixture.ctx,
    )
    .unwrap();
    let ResultData::Commits(commits) = response.result else {
        panic!("expected commits")
    };
    assert!(response.warnings.is_empty(), "{:?}", response.warnings);
    assert_eq!(commits[0].id, root.to_string());
    assert_eq!(commits[0].committed_ms, 30_000);
    assert_eq!(commits[0].author_name, b"Reader Test");
    assert_eq!(commits[0].files, Some(vec![b"a".to_vec()]));
    assert_eq!(commits[1].id, child.to_string());
    assert_eq!(commits[1].parents, [root.to_string()]);
    assert_eq!(commits[1].files, Some(vec![b"a".to_vec(), b"b".to_vec()]));
    assert!(fixture.ctx.progress_calls >= 5);
}

#[test]
fn commit_query_applies_start_inclusive_bounds_and_limit() {
    let mut fixture = Fixture::new();
    let tree = fixture.tree(&[]);
    let first = fixture.commit("HEAD", tree, &[], 1);
    let second = fixture.commit("HEAD", tree, &[first], 2);
    fixture.commit("HEAD", tree, &[second], 3);
    for (limit, expected) in [(0, vec![]), (1, vec![second]), (2, vec![second, first])] {
        let response = run(
            Request::Commits {
                repo: fixture.path(),
                start: Some(second.to_string()),
                since: Some(1_000),
                until: Some(2_000),
                limit: Some(limit),
                files: false,
            },
            &mut fixture.ctx,
        )
        .unwrap();
        let ResultData::Commits(commits) = response.result else {
            panic!("expected commits")
        };
        assert_eq!(
            commits.iter().map(|commit| &commit.id).collect::<Vec<_>>(),
            expected
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .iter()
                .collect::<Vec<_>>()
        );
        assert!(commits.iter().all(|commit| commit.files.is_none()));
    }
}

#[test]
fn summary_counts_changed_paths_by_utc_day_and_file() {
    let mut fixture = Fixture::new();
    let root = fixture.commit("HEAD", fixture.tree(&[("a", "one")]), &[], -1);
    let second = fixture.commit(
        "HEAD",
        fixture.tree(&[("a", "two"), ("b", "one")]),
        &[root],
        0,
    );
    fixture.commit("HEAD", fixture.tree(&[("b", "one")]), &[second], 60);
    let summary = history::summary(
        &fixture.repo,
        history::TimeRange::new(Some(-1000), Some(0)).unwrap(),
        &jiff::tz::TimeZone::UTC,
        &mut fixture.ctx,
        &mut Vec::new(),
    )
    .unwrap();
    assert_eq!(
        summary,
        Summary {
            total: 3,
            by_day: BTreeMap::from([(-86_400_000, 1), (0, 2)]),
            by_file: BTreeMap::from([(b"a".to_vec(), 2), (b"b".to_vec(), 1)]),
        }
    );
}

#[test]
fn summary_uses_local_day_boundaries_across_clock_changes() {
    let mut fixture = Fixture::new();
    let stamp = |time: &str| time.parse::<jiff::Timestamp>().unwrap();
    let mut parent = None;
    for time in [
        "2026-03-29T00:59:59Z",
        "2026-03-29T22:59:59Z",
        "2026-03-29T23:00:00Z",
        "2026-10-25T00:30:00Z",
        "2026-10-25T01:30:00Z",
        "2026-10-25T23:59:59Z",
        "2026-10-26T00:00:00Z",
    ] {
        let tree = fixture.tree(&[("a", time)]);
        parent = Some(fixture.commit("HEAD", tree, parent.as_slice(), stamp(time).as_second()));
    }
    let mut warnings = Vec::new();
    let summary = history::summary(
        &fixture.repo,
        history::TimeRange::new(None, None).unwrap(),
        &jiff::tz::TimeZone::get("Europe/London").unwrap(),
        &mut fixture.ctx,
        &mut warnings,
    )
    .unwrap();
    assert!(warnings.is_empty());
    assert_eq!(summary.total, 7);
    assert_eq!(
        summary.by_day,
        BTreeMap::from([
            (stamp("2026-03-29T00:00:00Z").as_millisecond(), 2),
            (stamp("2026-03-29T23:00:00Z").as_millisecond(), 1),
            (stamp("2026-10-24T23:00:00Z").as_millisecond(), 3),
            (stamp("2026-10-26T00:00:00Z").as_millisecond(), 1),
        ])
    );
}

#[test]
fn branches_report_current_upstream_and_divergence() {
    let mut fixture = Fixture::new();
    let tree = fixture.tree(&[]);
    let root = fixture.commit("HEAD", tree, &[], 1);
    let main = fixture.commit("HEAD", tree, &[root], 2);
    let remote = fixture.repo.git_dir().join("refs/remotes/origin");
    fs::create_dir_all(&remote).unwrap();
    let remote_id = fixture.commit("refs/remotes/origin/main", tree, &[root], 3);
    fs::write(remote.join("HEAD"), "ref: refs/remotes/origin/main\n").unwrap();
    fixture.config("[remote \"origin\"]\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n[branch \"main\"]\n\tremote = origin\n\tmerge = refs/heads/main\n");
    let response = fixture.branches();
    assert!(response.warnings.is_empty(), "{:?}", response.warnings);
    assert_eq!(
        response.result,
        ResultData::Branches(vec![
            Branch {
                name: b"main".to_vec(),
                target: main.to_string(),
                kind: BranchKind::Local,
                current: true,
                upstream: Some(b"origin/main".to_vec()),
                ahead_behind: Some(AheadBehind {
                    ahead: 1,
                    behind: 1
                })
            },
            Branch {
                name: b"origin/main".to_vec(),
                target: remote_id.to_string(),
                kind: BranchKind::RemoteTracking,
                current: false,
                upstream: None,
                ahead_behind: None
            },
        ])
    );
    fs::remove_file(remote.join("main")).unwrap();
    let response = fixture.branches();
    assert_eq!(response.warnings.len(), 1);
    assert_eq!(fixture.ctx.logs.last().unwrap().level, Level::Yellow);
    let ResultData::Branches(branches) = response.result else {
        panic!("expected branches")
    };
    assert_eq!(branches[0].upstream, Some(b"origin/main".to_vec()));
    assert_eq!(branches[0].ahead_behind, None);
}

#[test]
fn changes_read_staged_and_worktree_edits_without_writing_index() {
    let mut fixture = Fixture::new();
    fixture.commit("HEAD", fixture.tree(&[("a", "old")]), &[], 1);
    fixture.index(fixture.tree(&[("a", "staged"), ("b", "new")]));
    fs::write(fixture.path().join("a"), "unstaged").unwrap();
    let original = fs::read(fixture.repo.index_path()).unwrap();
    assert_eq!(
        fixture.changes().result,
        ResultData::Changes(vec![
            Change {
                path: b"a".to_vec(),
                location: ChangeLocation::Staged,
                kind: ChangeKind::Modified
            },
            Change {
                path: b"a".to_vec(),
                location: ChangeLocation::Worktree,
                kind: ChangeKind::Modified
            },
            Change {
                path: b"b".to_vec(),
                location: ChangeLocation::Staged,
                kind: ChangeKind::Added
            },
            Change {
                path: b"b".to_vec(),
                location: ChangeLocation::Worktree,
                kind: ChangeKind::Deleted
            },
        ])
    );
    assert_eq!(fs::read(fixture.repo.index_path()).unwrap(), original);
    fs::write(fixture.path().join("a"), "staged").unwrap();
    let ResultData::Changes(changes) = fixture.changes().result else {
        panic!("expected changes")
    };
    assert_eq!(changes.len(), 3);
    assert!(!fixture.ctx.data_dir.join("jobs").exists());
    assert!(fixture.ctx.progress_calls >= 4);
}

#[test]
fn untracked_modes_override_git_config_and_respect_ignore_rules() {
    let mut fixture = Fixture::new();
    let path = fixture.path();
    fs::create_dir(path.join("nested")).unwrap();
    fs::write(path.join("nested/one"), "one").unwrap();
    fs::write(path.join("nested/two"), "two").unwrap();
    fs::write(path.join(".gitignore"), "ignored\n").unwrap();
    fs::write(path.join("ignored"), "ignored").unwrap();
    fixture.config("[status]\n\tshowUntrackedFiles = no\n");
    for (mode, expected) in [
        (None, vec![".gitignore", "nested/one", "nested/two"]),
        (
            Some("files"),
            vec![".gitignore", "nested/one", "nested/two"],
        ),
        (Some("folders"), vec![".gitignore", "nested"]),
        (Some("none"), vec![]),
    ] {
        if let Some(mode) = mode {
            fixture.ctx.settings.insert("untracked".into(), mode.into());
        }
        let ResultData::Changes(changes) = fixture.changes().result else {
            panic!("expected changes")
        };
        assert!(
            changes
                .iter()
                .all(|change| change.kind == ChangeKind::Untracked)
        );
        assert_eq!(
            changes
                .into_iter()
                .map(|change| String::from_utf8(change.path).unwrap())
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn changes_skip_external_filters_without_running_commands() {
    let mut fixture = Fixture::new();
    let tree = fixture.tree(&[(".gitattributes", "a filter=outside\n"), ("a", "staged")]);
    fixture.commit("HEAD", tree, &[], 1);
    fixture.index(tree);
    fs::write(fixture.path().join(".gitattributes"), "a filter=outside\n").unwrap();
    fs::write(fixture.path().join("a"), "edited content").unwrap();
    fixture.config("[filter \"outside\"]\n\tclean = touch filter-ran\n\trequired = true\n");
    let response = fixture.changes();
    assert!(
        matches!(response.result, ResultData::Changes(changes) if changes.len() == 1 && changes[0].path == b"a")
    );
    assert_eq!(response.warnings.len(), 1);
    assert_eq!(fixture.ctx.logs[0].level, Level::Yellow);
    assert!(!fixture.path().join("filter-ran").exists());
}

#[test]
fn empty_and_bare_repositories_return_expected_results() {
    let mut fixture = Fixture::new();
    assert_eq!(
        run(commits(fixture.path()), &mut fixture.ctx)
            .unwrap()
            .result,
        ResultData::Commits(vec![])
    );
    assert_eq!(fixture.branches().result, ResultData::Branches(vec![]));
    let bare = fixture.root.join("bare");
    gix::init_bare(&bare).unwrap();
    assert!(matches!(
        run(Request::Changes { repo: bare }, &mut fixture.ctx),
        Err(Error::NoWorktree)
    ));
}

#[test]
fn invalid_inputs_return_errors() {
    let mut fixture = Fixture::new();
    assert!(matches!(
        run(commits(fixture.root.join("absent")), &mut fixture.ctx),
        Err(Error::Git(_))
    ));
    assert!(matches!(
        run(
            Request::Summary {
                repo: fixture.path(),
                since: Some(1),
                until: Some(0)
            },
            &mut fixture.ctx
        ),
        Err(Error::InvalidTimeRange)
    ));
    assert!(matches!(
        run(
            Request::Commits {
                repo: fixture.path(),
                start: Some("unknown".into()),
                since: None,
                until: None,
                limit: None,
                files: false
            },
            &mut fixture.ctx
        ),
        Err(Error::Git(_))
    ));
    fixture
        .ctx
        .settings
        .insert("untracked".into(), "invalid".into());
    assert!(
        matches!(run(Request::Changes { repo: fixture.path() }, &mut fixture.ctx), Err(Error::InvalidSetting(value)) if value == "invalid")
    );
    assert!(
        run(
            Request::Branches {
                repo: fixture.path()
            },
            &mut fixture.ctx
        )
        .is_ok()
    );
    fixture.ctx.settings.clear();
    fixture.ctx.data_dir = fixture.root.join("missing-data");
    assert!(matches!(
        run(commits(fixture.path()), &mut fixture.ctx),
        Err(Error::Io(_))
    ));
    fixture.ctx.stop_after_emits = Some(0);
    assert!(matches!(
        run(commits(fixture.path()), &mut fixture.ctx),
        Err(Error::Stopped)
    ));
}

#[test]
fn cleanup_removes_only_old_temp_files_in_the_data_folder() {
    let mut fixture = Fixture::new();
    let old = fixture.ctx.data_dir.join(".result.tmp-old");
    let young = fixture.ctx.data_dir.join(".result.tmp-young");
    let other = fixture.ctx.data_dir.join("report.tmp-old");
    let repo_temp = fixture.path().join(".result.tmp-old");
    for path in [&old, &young, &other, &repo_temp] {
        fs::write(path, b"").unwrap();
        if path != &young {
            fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(SystemTime::now() - Duration::from_secs(3700))
                .unwrap();
        }
    }
    let symlink = fixture.ctx.data_dir.join(".link.tmp-old");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&repo_temp, &symlink).unwrap();
    fixture.branches();
    assert!(!old.exists());
    assert!(young.is_file());
    assert!(other.is_file());
    assert!(repo_temp.is_file());
    #[cfg(unix)]
    assert!(symlink.is_symlink());
    assert_eq!(fixture.ctx.logs.len(), 1);
    assert_eq!(fixture.ctx.logs[0].level, Level::Info);
}

#[test]
fn merge_files_use_the_first_parent_and_keep_full_paths() {
    let mut fixture = Fixture::new();
    let root = fixture.commit("HEAD", fixture.tree(&[]), &[], 1);
    let main = fixture.commit("HEAD", fixture.tree(&[("same", "one")]), &[root], 2);
    let child = fixture.tree(&[("same", "two")]);
    let nested = fixture
        .repo
        .write_object(gix::objs::Tree {
            entries: vec![
                Entry {
                    mode: EntryKind::Tree.into(),
                    filename: "folder".into(),
                    oid: child,
                },
                Entry {
                    mode: EntryKind::Blob.into(),
                    filename: "same".into(),
                    oid: fixture.repo.write_blob("one").unwrap().detach(),
                },
            ],
        })
        .unwrap()
        .detach();
    let side = fixture.commit("refs/heads/side", nested, &[root], 3);
    let merge = fixture.commit("HEAD", nested, &[main, side], 4);
    let response = run(
        Request::Commits {
            repo: fixture.path(),
            start: None,
            since: None,
            until: None,
            limit: Some(1),
            files: true,
        },
        &mut fixture.ctx,
    )
    .unwrap();
    let ResultData::Commits(commits) = response.result else {
        panic!("expected commits")
    };
    assert_eq!(commits[0].id, merge.to_string());
    assert_eq!(commits[0].files, Some(vec![b"folder/same".to_vec()]));
}

#[test]
fn cleanup_leaves_the_repository_untouched_when_it_is_the_data_folder() {
    let mut fixture = Fixture::new();
    fixture.ctx.data_dir = fixture.path();
    let old = fixture.path().join(".result.tmp-old");
    fs::File::create(&old)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3700))
        .unwrap();
    let response = fixture.branches();
    assert!(old.is_file());
    assert_eq!(response.warnings.len(), 1);
    assert_eq!(fixture.ctx.logs[0].level, Level::Yellow);
}
