use super::*;
use au_core::TestCtx;
use std::fs::FileTimes;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicU64, Ordering};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "au-secret-finder-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn ctx(&self) -> TestCtx<Response> {
        TestCtx::new(&self.0)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn text(value: &str) -> Request {
    Request::Scan {
        input: Input::Text(value.into()),
    }
}

fn file(path: &Path) -> Request {
    Request::Scan {
        input: Input::File(path.to_path_buf()),
    }
}

fn alphabet(count: usize) -> String {
    "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0iL"
        .chars()
        .cycle()
        .take(count)
        .collect()
}

#[test]
fn all_rules_load_and_compile() {
    let rules = rules();
    assert_eq!(
        rules.failed.iter().map(String::as_str).collect::<Vec<_>>(),
        UNCOMPILABLE_RULES
    );
    assert!(
        rules.allowlist_failed.is_empty(),
        "allowlists failed: {:?}",
        rules.allowlist_failed
    );
    assert_eq!(
        rules.rules.len() + rules.path_rules.len() + rules.failed.len(),
        222
    );
    assert!(rules.keyword_set.is_some());
}

#[test]
fn recognises_realistic_formats_by_rule_id() {
    let scratch = Scratch::new();
    let mut ctx = scratch.ctx();
    let samples = [
        ("aws-access-token", format!("AKIA{}", "ABCDEFGHIJKLMNOP")),
        ("github-pat", format!("ghp_{}", alphabet(36))),
        ("gitlab-pat", format!("glpat-{}", alphabet(20))),
        (
            "slack-bot-token",
            format!("xoxb-{}-{}", "0123456789", "9876543210"),
        ),
        ("stripe-access-token", format!("sk_live_{}", alphabet(10))),
        (
            "openai-api-key",
            format!("sk-{}T3BlbkFJ{}", alphabet(20), alphabet(20)),
        ),
        (
            "anthropic-api-key",
            format!("sk-ant-api03-{}AA", alphabet(93)),
        ),
        ("gcp-api-key", format!("AIza{}", alphabet(35))),
        (
            "private-key",
            format!(
                "-----BEGIN RSA PRIVATE KEY-----\n{}\n-----END RSA PRIVATE KEY-----",
                "MIIEowIBAAKCAQEA".repeat(6)
            ),
        ),
        (
            "jwt",
            format!("ey{}.ey{}.{}", alphabet(20), alphabet(20), alphabet(12)),
        ),
    ];
    for (kind, value) in samples {
        let response = run(text(&value), &mut ctx).unwrap();
        assert!(
            response.findings.iter().any(|finding| finding.kind == kind),
            "expected {kind} in {response:?}"
        );
        assert!(
            !format!("{response:?}").contains(&value),
            "the full value leaked for {kind}"
        );
    }
}

#[test]
fn plain_prose_produces_no_findings() {
    let scratch = Scratch::new();
    let response = run(
        text("The quick brown fox jumps over the lazy dog.\nThis file explains ordinary things.\n"),
        &mut scratch.ctx(),
    )
    .unwrap();
    assert!(response.findings.is_empty(), "{response:?}");
}

#[test]
fn finds_labelled_values_and_high_entropy_strings_once_each() {
    let scratch = Scratch::new();
    let quoted = r#"a b\"secret"#;
    let random = "F3zKm8B0Vn7Lq2Xj9Rp4";
    let input = format!(
        "é DB_PASSWORD=\"{quoted}\"\r\n'api_key': 'abcdefgh'\ntoken=xy\n{random}\nordinary word AAAAAAAAAAAAAAAAAAAAAA\n"
    );
    let response = run(text(&input), &mut scratch.ctx()).unwrap();
    assert_eq!(
        response
            .findings
            .iter()
            .map(|finding| (
                finding.kind.as_str(),
                finding.line,
                finding.column,
                finding.prefix.as_str()
            ))
            .collect::<Vec<_>>(),
        [
            ("password", 1, 16, "a b\\"),
            ("api-key", 2, 13, "abcd"),
            ("token", 3, 7, ""),
            ("high-entropy", 4, 1, "F3zK"),
        ],
    );
    let json = format!("{response:?}");
    assert!(!json.contains(random));
    assert!(!json.contains("secret"));
    assert!(response.warnings.is_empty());
}

#[test]
fn file_scan_skips_invalid_utf8_and_reads_again_with_same_job_id() {
    let scratch = Scratch::new();
    let mut ctx = scratch.ctx();
    let path = scratch.0.join("input");
    let request = || file(&path);
    let input = b"\xff\ntoken=abcdefghi\n";
    fs::write(&path, input).unwrap();
    let response = run(request(), &mut ctx).unwrap();
    assert_eq!(response.findings[0].line, 2);
    assert_eq!(response.warnings, ["Skipped invalid UTF-8 at line 1"]);
    assert_eq!(ctx.logs[0].level, Level::Yellow);
    assert_eq!(fs::read(&path).unwrap(), input);
    fs::write(&path, b"plain text").unwrap();
    let response = run(request(), &mut ctx).unwrap();
    assert!(response.findings.is_empty());
    assert!(response.warnings.is_empty());
    assert!(!response.exposure.in_git_repo);
    assert!(!scratch.0.join("jobs").exists());
}

#[test]
fn unreadable_inputs_are_reported() {
    let scratch = Scratch::new();
    let mut ctx = scratch.ctx();
    for path in [scratch.0.join("missing"), scratch.0.clone()] {
        let response = run(
            Request::Scan {
                input: Input::File(path),
            },
            &mut ctx,
        )
        .unwrap();
        assert!(response.findings.is_empty());
        assert_eq!(response.warnings.len(), 1);
    }
    assert_eq!(ctx.progress_calls, 2);
    assert!(ctx.logs.iter().all(|log| log.level == Level::Yellow));
}

#[test]
fn reports_readability_git_and_sync_exposure() {
    let scratch = Scratch::new();
    let mut ctx = scratch.ctx();
    let path = scratch.0.join("plain.txt");
    fs::write(&path, "ordinary text\n").unwrap();

    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let response = run(file(&path), &mut ctx).unwrap();
    assert!(!response.exposure.readable_by_others);
    assert!(!response.exposure.in_git_repo);
    assert_eq!(response.exposure.tracked_by_git, None);
    assert_eq!(response.exposure.synced_folder, None);

    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let response = run(file(&path), &mut ctx).unwrap();
    assert!(response.exposure.readable_by_others);

    fs::create_dir(scratch.0.join(".git")).unwrap();
    let response = run(file(&path), &mut ctx).unwrap();
    assert!(response.exposure.in_git_repo);
    if Command::new("git").arg("--version").output().is_ok() {
        assert_eq!(response.exposure.tracked_by_git, Some(false));
    }

    fs::create_dir(scratch.0.join(".stfolder")).unwrap();
    let response = run(file(&path), &mut ctx).unwrap();
    assert_eq!(
        response.exposure.synced_folder.as_deref(),
        Some("Syncthing")
    );
}

#[test]
fn stopping_returns_early() {
    let scratch = Scratch::new();
    let mut ctx = scratch.ctx();
    ctx.stop_after_emits = Some(0);
    let response = run(text("password=abcdefgh"), &mut ctx).unwrap();
    assert!(response.stopped);
    assert!(response.findings.is_empty());
    assert_eq!(ctx.progress_calls, 0);
}

#[test]
fn removes_only_stale_temp_files() {
    let scratch = Scratch::new();
    let mut ctx = scratch.ctx();
    let old = scratch.0.join(".scan.tmp-old");
    let fresh = scratch.0.join(".scan.tmp-fresh");
    let unrelated = scratch.0.join("scan.tmp-old");
    let old_time = SystemTime::now() - Duration::from_secs(3601);
    for path in [&old, &unrelated] {
        File::create(path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(old_time))
            .unwrap();
    }
    File::create(&fresh).unwrap();

    assert_eq!(run(text(""), &mut ctx).unwrap(), Response::default());
    assert!(!old.exists());
    assert!(fresh.exists());
    assert!(unrelated.exists());
    assert_eq!(ctx.logs.len(), 1);
    assert_eq!(ctx.logs[0].level, Level::Info);
}

#[test]
fn masks_only_the_secret_not_the_rest_of_the_file() {
    let text = format!("abc12\n{}", "x".repeat(100));
    let mut response = Response::default();
    push_finding(&mut response, "short", &text, 0, 5);
    assert_eq!(response.findings[0].prefix, "");
}

#[test]
fn reports_cleanup_error() {
    let scratch = Scratch::new();
    let mut ctx = scratch.ctx();
    ctx.data_dir = scratch.0.join("missing");
    let error = run(text(""), &mut ctx).unwrap_err();
    assert!(matches!(error, Error::Cleanup(_)));
    assert!(error.to_string().contains("cannot clean"));
}
