use super::*;
use au_core::TestCtx;
use std::fs::FileTimes;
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

#[test]
fn identifies_known_formats_and_masks_values() {
    let scratch = Scratch::new();
    let mut ctx = scratch.ctx();
    for (value, kind) in [
        (format!("ghp_{}", "a".repeat(36)), Kind::GitHub),
        (format!("github_pat_{}", "x".repeat(70)), Kind::GitHub),
        (format!("sk-proj-{}", "b".repeat(24)), Kind::OpenAi),
        (format!("sk-{}", "b".repeat(48)), Kind::OpenAi),
        ("AKIAABCDEFGHIJKLMNOP".into(), Kind::AwsAccessKey),
        ("ASIAABCDEFGHIJKLMNOP".into(), Kind::AwsAccessKey),
        ("xoxb-12345-67890".into(), Kind::Slack),
        ("sk_live_abcdefghijklmnop".into(), Kind::Stripe),
        (format!("npm_{}", "c".repeat(36)), Kind::Npm),
        ("eyJAAAAA.eyJBBBBB.cccccccc".into(), Kind::Jwt),
    ] {
        let response = run(text(&format!("é\nVALUE={value}\n")), &mut ctx).unwrap();
        let prefix = value.chars().take(4).collect();
        assert_eq!(
            response.findings,
            vec![Finding {
                kind,
                line: 2,
                column: 7,
                prefix
            }]
        );
        assert!(!format!("{response:?}").contains(&value));
    }
    assert_eq!(ctx.progress_calls, 20);
    assert!(ctx.logs.is_empty());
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
                &finding.kind,
                finding.line,
                finding.column,
                finding.prefix.as_str()
            ))
            .collect::<Vec<_>>(),
        [
            (&Kind::Password, 1, 16, "a b\\"),
            (&Kind::ApiKey, 2, 13, "abcd"),
            (&Kind::Token, 3, 7, ""),
            (&Kind::HighEntropy, 4, 1, "F3zK"),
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
    let request = || Request::Scan {
        input: Input::File(path.clone()),
    };
    let input = b"\xff\ntoken=abcdefghi\n";
    fs::write(&path, input).unwrap();
    let response = run(request(), &mut ctx).unwrap();
    assert_eq!(response.findings[0].line, 2);
    assert_eq!(response.warnings, ["Skipped invalid UTF-8 at line 1"]);
    assert_eq!(ctx.logs[0].level, Level::Yellow);
    assert_eq!(fs::read(&path).unwrap(), input);
    fs::write(&path, b"plain text").unwrap();
    assert_eq!(run(request(), &mut ctx).unwrap(), Response::default());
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
fn reports_cleanup_error() {
    let scratch = Scratch::new();
    let mut ctx = scratch.ctx();
    ctx.data_dir = scratch.0.join("missing");
    let error = run(text(""), &mut ctx).unwrap_err();
    assert!(matches!(error, Error::Cleanup(_)));
    assert!(error.to_string().contains("cannot clean"));
}
