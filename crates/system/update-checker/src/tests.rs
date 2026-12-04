use super::*;
use au_core::TestCtx;
use std::fs::{File, FileTimes, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

static SCRIPT_ACCESS: Mutex<()> = Mutex::new(());

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "au-update-checker-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let ctx = TestCtx::new(&dir)
            .with_setting("dnf_path", dir.join("dnf").to_str().unwrap())
            .with_setting("flatpak_path", dir.join("flatpak").to_str().unwrap());
        Self(ctx)
    }

    fn script(&self, name: &str, body: &str) {
        let _lock = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.0.data_dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(path, Permissions::from_mode(0o700)).unwrap();
    }

    fn check(&mut self) -> Result<Response, Error> {
        let _lock = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        run(Request::Check, &mut self.0)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
}

#[test]
fn reports_updates_and_pending_rpm_security_by_arch() {
    let mut scratch = Scratch::new();
    scratch.script("dnf", r#"
case "$*" in
'-q --setopt=skip_if_unavailable=False repoquery --upgrades --latest-limit=1 --queryformat=%{name} %{arch} %{evr}')
  printf '%s\n' 'web-server x86_64 1:3-2' 'web-server i686 1:3-2' 'editor noarch 2-1' 'editor noarch 2-1' ;;
'-q --setopt=skip_if_unavailable=False advisory list --updates --security --json')
  printf '%s\n' '[{"nevra":"web-server-1:3-1.x86_64"}]' ;;
*) exit 99 ;;
esac
"#);
    scratch.script(
        "flatpak",
        r#"
test "$1" = remote-ls && test "$3" = --updates && test "$6" = --columns=ref,commit || exit 99
case "$2" in
--system) printf 'app/org.example.Editor/x86_64/stable\t123456789abc\n' ;;
--user) printf 'runtime/org.example.Platform/aarch64/1\tabc123456789\n' ;;
*) exit 99 ;;
esac
"#,
    );
    let response = scratch.check().unwrap();
    assert!(response.unreadable.is_empty(), "{response:?}");
    let rpms: Vec<_> = response
        .rpms
        .iter()
        .map(|r| (r.name.as_str(), r.arch.as_str(), r.evr.as_str(), r.security))
        .collect();
    assert_eq!(
        rpms,
        vec![
            ("editor", "noarch", "2-1", Some(false)),
            ("web-server", "i686", "1:3-2", Some(false)),
            ("web-server", "x86_64", "1:3-2", Some(true)),
        ]
    );
    assert_eq!(response.flatpaks.len(), 2);
    assert_eq!(response.flatpaks[0].installation, Installation::System);
    assert_eq!(
        response.flatpaks[0].reference,
        "app/org.example.Editor/x86_64/stable"
    );
    assert_eq!(response.flatpaks[1].installation, Installation::User);
    assert_eq!(response.flatpaks[1].commit, "abc123456789");
    assert!(
        response
            .flatpaks
            .iter()
            .all(|update| update.security.is_none())
    );
    assert!(!response.stopped);
    assert!(scratch.0.progress_calls >= 11);
}

#[test]
fn repeats_the_read_for_the_same_job_id() {
    let mut scratch = Scratch::new();
    scratch.script("dnf", "exit 0");
    scratch.script("flatpak", "exit 0");
    assert_eq!(scratch.check().unwrap(), Response::default());
    scratch.script(
        "flatpak",
        "printf 'app/org.example.Editor/x86_64/stable\t123456789abc\n'",
    );
    assert_eq!(scratch.check().unwrap().flatpaks.len(), 2);
    assert!(!scratch.0.data_dir.join("jobs").exists());
}

#[test]
fn reports_partial_results_and_tool_errors() {
    let mut scratch = Scratch::new();
    scratch.script(
        "dnf",
        r#"
case "$3" in
repoquery) printf '%s\n' 'bad row' 'editor noarch 2-1' ;;
advisory) printf '%s\n' 'offline' >&2; exit 1 ;;
esac
"#,
    );
    scratch.script(
        "flatpak",
        r#"
case "$2" in
--system) printf '\377' ;;
--user) printf '%s\n' 'cannot reach a remote' >&2
        printf '%s\n' 'bad row' 'app/org.example.Editor/x86_64/stable 123456789abc' ;;
esac
"#,
    );
    let response = scratch.check().unwrap();
    assert_eq!(response.rpms.len(), 1);
    assert_eq!(response.rpms[0].security, None);
    assert_eq!(response.flatpaks.len(), 1);
    assert_eq!(response.unreadable.len(), 5, "{response:?}");
    assert!(response.unreadable[1].error.contains("offline"));
    assert_eq!(scratch.0.logs.len(), 5);
    assert!(
        scratch
            .0
            .logs
            .iter()
            .all(|line| line.level == Level::Yellow)
    );
}

#[test]
fn reports_missing_tools() {
    let mut scratch = Scratch::new();
    let response = scratch.check().unwrap();
    assert_eq!(response.unreadable.len(), 3);
    assert!(response.rpms.is_empty() && response.flatpaks.is_empty());
}

#[test]
fn reports_invalid_security_json_and_package_names() {
    let mut scratch = Scratch::new();
    scratch.script("flatpak", "exit 0");
    for advisory in ["not JSON by any means", r#"[{"nevra":"broken"}]"#] {
        scratch.script(
            "dnf",
            &format!("case \"$3\" in repoquery) echo 'editor noarch 2-1';; advisory) echo '{advisory}';; esac"),
        );
        let response = scratch.check().unwrap();
        assert_eq!(response.rpms[0].security, None);
        assert_eq!(response.unreadable.len(), 1, "{response:?}");
    }
}

#[test]
fn rejects_bad_paths() {
    let mut scratch = Scratch::new();
    for (name, value) in [
        ("dnf_path", ""),
        ("flatpak_path", "relative"),
        ("flatpak_path", "/bad\0path"),
    ] {
        let previous = scratch
            .0
            .settings
            .insert(name.into(), value.into())
            .unwrap();
        assert_eq!(scratch.check(), Err(Error::InvalidPathSetting(name)));
        scratch.0.settings.insert(name.into(), previous);
    }
}

#[test]
fn stops_without_starting_any_tool_with_defaults() {
    let mut scratch = Scratch::new();
    scratch.0.settings.clear();
    scratch.0.stop_after_emits = Some(0);
    let response = scratch.check().unwrap();
    assert_eq!(
        response,
        Response {
            stopped: true,
            ..Response::default()
        }
    );
    assert_eq!(scratch.0.progress_calls, 0);
}

#[test]
fn removes_only_old_temp_files_and_logs_the_removal() {
    let mut scratch = Scratch::new();
    scratch.script("dnf", "exit 0");
    scratch.script("flatpak", "exit 0");
    let old = scratch.0.data_dir.join(".cache.tmp-stale");
    let fresh = scratch.0.data_dir.join(".cache.tmp-recent");
    let normal = scratch.0.data_dir.join("cache.tmp-normal");
    let hidden = scratch.0.data_dir.join(".tmp-hidden");
    for path in [&old, &normal, &hidden] {
        File::create(path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(3601)))
            .unwrap();
    }
    fs::write(&fresh, "").unwrap();

    assert_eq!(scratch.check().unwrap(), Response::default());
    assert!(!old.exists());
    assert!(fresh.exists() && normal.exists() && hidden.exists());
    assert_eq!(scratch.0.logs.len(), 1);
    assert_eq!(scratch.0.logs[0].level, Level::Info);
    assert!(scratch.0.logs[0].message.contains(".cache.tmp-stale"));
}
