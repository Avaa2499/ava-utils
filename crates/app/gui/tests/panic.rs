//! A job thread that panics ends the job as failed instead of leaving it running.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use au_core::locks::Status;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};

struct Offscreen(Rc<MinimalSoftwareWindow>);

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

struct Panics {
    runs: Arc<AtomicUsize>,
}

impl gui::Backend for Panics {
    fn manifests(&self) -> Vec<&'static str> {
        vec![
            "name = \"notes\"\ndescription = \"text you write → stored notes\"\n[[commands]]\nname = \"create\"\nhelp = \"Save a new note: create <title> <body>\"\n",
        ]
    }

    fn status(&self, _name: &str) -> Result<Status, String> {
        Ok(Status::Running)
    }

    fn start(&self, _name: &str) -> Result<(), String> {
        Ok(())
    }

    fn check(&self, _name: &str, _line: &[String]) -> Result<bool, String> {
        Ok(false)
    }

    fn run(
        &self,
        _name: &str,
        _line: &[String],
        _approved: bool,
        _stop: &AtomicBool,
        _on_line: &mut dyn FnMut(String),
    ) -> Result<String, String> {
        self.runs.fetch_add(1, Ordering::Relaxed);
        panic!("the backend broke");
    }

    fn install_dir(&self) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("au-gui-panic-{}", std::process::id()))
    }
}

#[test]
fn a_panicking_job_ends_as_failed() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    window.set_size(slint::PhysicalSize::new(1320, 820));
    slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();

    let runs = Arc::new(AtomicUsize::new(0));
    let gui = gui::build(Arc::new(Panics { runs: runs.clone() })).unwrap();
    let ui = gui.window();
    ui.invoke_pick_cmd("create".into());
    ui.set_args_text("shopping \"eggs, milk\"".into());
    ui.invoke_run_clicked();

    let deadline = Instant::now() + Duration::from_secs(5);
    while ui.get_job_state() != 2 {
        assert!(Instant::now() < deadline, "the job stayed running");
        std::thread::sleep(Duration::from_millis(20));
        slint::platform::update_timers_and_animations();
    }
    assert_eq!(ui.get_job_output(), "the job thread panicked");
    assert!(!ui.get_job_running());

    // The job no longer counts as running, so Run starts a new one.
    ui.invoke_run_clicked();
    while runs.load(Ordering::Relaxed) != 2 {
        assert!(Instant::now() < deadline, "Run did not start a new job");
        std::thread::sleep(Duration::from_millis(20));
    }
}
