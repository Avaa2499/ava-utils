//! Presses the window's buttons with a fake backend to test approval, results and saved choices.

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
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

struct Fake {
    install: std::path::PathBuf,
    sent: Mutex<Vec<(String, Vec<String>)>>,
}

impl gui::Backend for Fake {
    fn manifests(&self) -> Vec<&'static str> {
        vec![
            "name = \"notes\"\ndescription = \"text you write → stored notes\"\n[[commands]]\nname = \"create\"\nhelp = \"Save a new note: create <title> <body>\"\n[[commands]]\nname = \"delete\"\nhelp = \"Delete a note: delete <title>\"\npermanent = true\n",
            "name = \"file-watcher\"\ndescription = \"folders → paths that changed\"\nlistener = true\n[[commands]]\nname = \"watch\"\nhelp = \"Watch folders: watch <folder>\"\n",
        ]
    }

    fn status(&self, _name: &str) -> Result<Status, String> {
        Ok(Status::Running)
    }

    fn start(&self, _name: &str) -> Result<(), String> {
        Ok(())
    }

    fn check(&self, name: &str, line: &[String]) -> Result<bool, String> {
        match (name, line[0].as_str(), line.len()) {
            ("notes", "delete", 2) => Ok(true),
            ("notes", "create", 3) | ("file-watcher", "watch", 2) => Ok(false),
            _ => Err("create needs a title and a body".into()),
        }
    }

    fn run(
        &self,
        name: &str,
        line: &[String],
        approved: bool,
        stop: &AtomicBool,
        on_line: &mut dyn FnMut(String),
    ) -> Result<String, String> {
        assert_eq!(approved, line[0] == "delete");
        self.sent
            .lock()
            .unwrap()
            .push((name.to_string(), line.to_vec()));
        if line[0] == "watch" {
            on_line("{\"result\": \"/tmp/a\"}".into());
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(10));
            }
            return Err("stopped".into());
        }
        let action = if line[0] == "delete" {
            "deleted"
        } else {
            "saved"
        };
        Ok(format!("{{{action:?}: {:?}}}", line[1]))
    }

    fn install_dir(&self) -> std::path::PathBuf {
        self.install.clone()
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
        slint::platform::update_timers_and_animations();
    }
}

#[test]
fn yes_flow_and_saved_choices() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    window.set_size(slint::PhysicalSize::new(1320, 820));
    slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();

    let dir = std::env::temp_dir().join(format!("au-gui-flow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let backend = Arc::new(Fake {
        install: dir.clone(),
        sent: Mutex::default(),
    });
    let gui = gui::build(backend.clone()).unwrap();
    gui.show().unwrap();
    let ui = gui.window();

    // Bad arguments: refused before the yes, nothing sent.
    ui.invoke_select("notes".into());
    ui.invoke_pick_cmd("create".into());
    assert_eq!(ui.get_args_hint(), "<title> <body>");
    ui.set_args_text("shopping".into());
    ui.invoke_run_clicked();
    assert!(!ui.get_confirm_open());
    assert!(ui.get_run_error().contains("title and a body"));

    ui.invoke_pick_cmd("delete".into());
    let open_confirm = || {
        ui.set_args_text("shopping".into());
        ui.invoke_run_clicked();
        assert!(ui.get_confirm_open());
    };
    let assert_cancelled = |action: &str| {
        assert!(
            !ui.get_confirm_open(),
            "{action} left the confirmation open"
        );
        ui.invoke_confirm_yes();
        assert!(
            !ui.get_job_shown(),
            "{action} allowed a job after cancellation"
        );
        assert!(backend.sent.lock().unwrap().is_empty());
    };

    open_confirm();
    ui.invoke_select("file-watcher".into());
    assert_cancelled("switching crate");
    ui.invoke_select("notes".into());
    ui.invoke_pick_cmd("delete".into());

    open_confirm();
    ui.invoke_pick_cmd("create".into());
    assert_cancelled("picking a command");

    ui.invoke_pick_cmd("delete".into());
    open_confirm();
    ui.invoke_pick_page("about".into());
    assert_cancelled("picking a page");

    open_confirm();
    ui.invoke_pick_cat("all".into());
    assert_cancelled("picking a category from another page");

    // No at the yes: nothing sent.
    open_confirm();
    ui.invoke_select("notes".into());
    assert!(ui.get_confirm_open());
    assert_eq!(ui.get_confirm_args(), "[\"shopping\"]");
    ui.invoke_confirm_no();
    assert!(!ui.get_confirm_open());
    assert_eq!(ui.get_job_state(), 3);
    assert!(backend.sent.lock().unwrap().is_empty());

    // Yes: sent once, the reply shows.
    ui.invoke_run_clicked();
    assert!(ui.get_confirm_open());
    let confirmed_crate = ui.get_confirm_crate();
    assert_eq!(confirmed_crate, "notes");
    ui.invoke_confirm_yes();
    wait_until("the reply", || ui.get_job_state() == 1);
    assert!(
        ui.get_job_output().contains("\"deleted\": \"shopping\""),
        "{}",
        ui.get_job_output()
    );
    assert_eq!(
        *backend.sent.lock().unwrap(),
        vec![(
            confirmed_crate.to_string(),
            vec!["delete".to_string(), "shopping".into()]
        )]
    );

    ui.invoke_pick_cmd("create".into());
    ui.set_args_text("shopping \"eggs, milk\"".into());
    ui.invoke_run_clicked();
    assert!(!ui.get_confirm_open());
    wait_until("the saved note", || {
        ui.get_job_output().contains("\"saved\": \"shopping\"")
    });
    assert_eq!(
        backend.sent.lock().unwrap().last().unwrap().1,
        ["create", "shopping", "eggs, milk"]
    );

    // A job that gives results over time shows them, and Stop ends it.
    ui.invoke_select("file-watcher".into());
    ui.invoke_pick_cmd("watch".into());
    ui.set_args_text("/tmp".into());
    ui.invoke_run_clicked();
    assert!(!ui.get_confirm_open());
    wait_until("the first result", || {
        ui.get_job_output().contains("/tmp/a")
    });
    assert!(ui.get_job_running());
    ui.invoke_stop_job();
    wait_until("the stop", || ui.get_job_state() == 4);
    assert!(!ui.get_job_running());

    // Logs: every crate's lines merged, newest first, filtered by level and text.
    let logs = dir.join("notes/logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(
        logs.join("notes.log"),
        "2026-12-03 09:00:01 info notes: started\n2026-12-03 09:00:05 red notes: disk full\n",
    )
    .unwrap();
    let logs = dir.join("file-watcher/logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(
        logs.join("file-watcher.log"),
        "2026-12-03 09:00:03 yellow file-watcher: slow\n",
    )
    .unwrap();
    ui.invoke_pick_page("logs".into());
    assert_eq!(ui.get_page(), "logs");
    let messages = |ui: &gui::AppWindow| -> Vec<String> {
        use slint::Model;
        ui.get_log_lines()
            .iter()
            .map(|l| l.message.to_string())
            .collect()
    };
    assert_eq!(messages(ui), ["disk full", "slow", "started"]);
    ui.invoke_pick_log_level(1);
    assert_eq!(messages(ui), ["disk full", "slow"]);
    ui.invoke_log_query_changed("WATCHER".into());
    assert_eq!(messages(ui), ["slow"]);
    ui.invoke_pick_cat("all".into());
    assert_eq!(ui.get_page(), "crates");

    // Choices are saved to config.toml.
    ui.invoke_fav("notes".into());
    ui.invoke_pick_palette(2);
    ui.invoke_set_dark(false);
    let text = std::fs::read_to_string(dir.join("config.toml")).unwrap();
    assert!(text.contains("[gui]"), "{text}");
    assert!(text.contains("palette = \"Hearth\""), "{text}");
    assert!(text.contains("dark = false"), "{text}");
    assert!(text.contains("favourites = [\"notes\"]"), "{text}");
}
