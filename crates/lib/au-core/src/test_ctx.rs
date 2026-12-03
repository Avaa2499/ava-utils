use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::{Ctx, Level};

/// One line a crate logged during a test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub level: Level,
    pub message: String,
}

/// A [`Ctx`] for tests: records everything the crate did, so a test can check it.
pub struct TestCtx<R> {
    pub settings: HashMap<String, String>,
    pub data_dir: PathBuf,
    pub progress_calls: usize,
    pub logs: Vec<LogLine>,
    pub emitted: Vec<R>,
    /// `stopping()` returns true once this many `emit` calls have happened.
    /// `None` means never.
    pub stop_after_emits: Option<usize>,
    /// What `job_id()` returns. `"job-1"` unless set.
    pub job_id: String,
}

impl<R> TestCtx<R> {
    /// A test context whose data folder is `data_dir` (created if missing).
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        std::fs::create_dir_all(&data_dir).expect("create test data folder");
        Self {
            settings: HashMap::new(),
            data_dir,
            progress_calls: 0,
            logs: Vec::new(),
            emitted: Vec::new(),
            stop_after_emits: None,
            job_id: "job-1".to_string(),
        }
    }

    /// Set a setting, as config or a flow would.
    pub fn with_setting(mut self, name: &str, value: &str) -> Self {
        self.settings.insert(name.to_string(), value.to_string());
        self
    }

    /// Set the job ID, as the sender of a job would.
    pub fn with_job_id(mut self, id: &str) -> Self {
        self.job_id = id.to_string();
        self
    }
}

impl<R> Ctx<R> for TestCtx<R> {
    fn progress(&mut self) {
        self.progress_calls += 1;
    }

    fn setting(&self, name: &str) -> Option<String> {
        self.settings.get(name).cloned()
    }

    fn log(&mut self, level: Level, message: &str) {
        self.logs.push(LogLine {
            level,
            message: message.to_string(),
        });
    }

    fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn emit(&mut self, result: R) {
        self.emitted.push(result);
    }

    fn job_id(&self) -> &str {
        &self.job_id
    }

    fn stopping(&self) -> bool {
        self.stop_after_emits
            .is_some_and(|n| self.emitted.len() >= n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("au-core-test-{name}-{}", std::process::id()))
    }

    #[test]
    fn records_progress_logs_and_emits() {
        let mut ctx: TestCtx<u32> = TestCtx::new(scratch("records"));
        ctx.progress();
        ctx.progress();
        ctx.log(Level::Yellow, "slow");
        ctx.emit(7);
        assert_eq!(ctx.progress_calls, 2);
        assert_eq!(
            ctx.logs,
            vec![LogLine {
                level: Level::Yellow,
                message: "slow".into()
            }]
        );
        assert_eq!(ctx.emitted, vec![7]);
        assert!(ctx.data_dir().is_dir());
    }

    #[test]
    fn settings_come_back() {
        let ctx: TestCtx<()> = TestCtx::new(scratch("settings")).with_setting("folder", "~/Photos");
        assert_eq!(ctx.setting("folder").as_deref(), Some("~/Photos"));
        assert_eq!(ctx.setting("missing"), None);
    }

    #[test]
    fn job_id_is_set_or_default() {
        let ctx: TestCtx<()> = TestCtx::new(scratch("job"));
        assert_eq!(ctx.job_id(), "job-1");
        let ctx: TestCtx<()> = TestCtx::new(scratch("job2")).with_job_id("au-42");
        assert_eq!(ctx.job_id(), "au-42");
    }

    #[test]
    fn stops_after_set_number_of_emits() {
        let mut ctx: TestCtx<u8> = TestCtx::new(scratch("stop"));
        ctx.stop_after_emits = Some(2);
        assert!(!ctx.stopping());
        ctx.emit(1);
        assert!(!ctx.stopping());
        ctx.emit(2);
        assert!(ctx.stopping());
    }

    #[test]
    fn works_as_dyn_ctx() {
        fn run(ctx: &mut dyn Ctx<String>) {
            ctx.progress();
            ctx.emit("done".into());
        }
        let mut ctx: TestCtx<String> = TestCtx::new(scratch("dyn"));
        run(&mut ctx);
        assert_eq!(ctx.emitted, vec!["done".to_string()]);
    }
}
