//! The GUI: a front end for `au`. Each button saves typing a command.
//!
//! The program hands it a [`Backend`]: the crates' manifests, their status and a way to start
//! them. Closing the window never stops a crate.

mod args;
mod logs;
mod palettes;
mod settings;

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use au_core::locks::Status;
use slint::{Color, ModelRc, SharedString, VecModel};

use palettes::{PALETTES, Tokens as PaletteTokens};

slint::include_modules!();

include!(concat!(env!("OUT_DIR"), "/groups.rs"));

/// What the GUI needs from the program.
pub trait Backend: Send + Sync + 'static {
    /// The text of every crate's `manifest.toml`.
    fn manifests(&self) -> Vec<&'static str>;
    /// Whether the crate runs, without starting it.
    fn status(&self, name: &str) -> Result<Status, String>;
    /// Start the crate if it isn't running, with the two locks.
    fn start(&self, name: &str) -> Result<(), String>;
    /// Check a command line and return whether it needs approval. Sends nothing.
    fn check(&self, name: &str, line: &[String]) -> Result<bool, String>;
    /// Send the job with any approval from the window. Blocks until the reply; each result given over
    /// time and each warning goes to `on_line`; setting `stop` ends the job.
    fn run(
        &self,
        name: &str,
        line: &[String],
        approved: bool,
        stop: &AtomicBool,
        on_line: &mut dyn FnMut(String),
    ) -> Result<String, String>;
    /// The install folder: the folder of the program file, holding `config.toml` and one
    /// folder per crate.
    fn install_dir(&self) -> PathBuf;
}

/// What a job's thread has to tell the window.
#[derive(Default)]
struct JobShared {
    /// The job's output so far, each line ending in a newline: only its end is kept.
    output: String,
    /// The start of `output` was cut to keep only its end.
    cut: bool,
    outcome: Option<Result<String, String>>,
    took: Option<Duration>,
}

/// Keep only the last `OUTPUT_SHOWN` bytes of `text`, cut on a character boundary. Returns
/// whether something was cut.
fn keep_end(text: &mut String) -> bool {
    if text.len() <= OUTPUT_SHOWN {
        return false;
    }
    let mut cut = text.len() - OUTPUT_SHOWN;
    while !text.is_char_boundary(cut) {
        cut += 1;
    }
    text.replace_range(..cut, "");
    true
}

impl JobShared {
    fn push_line(&mut self, line: String) {
        self.output.push_str(&line);
        self.output.push('\n');
        self.cut |= keep_end(&mut self.output);
    }
}

/// Ends the job if the job thread panics: the outcome is still missing when this drops.
struct IfPanicked<'a> {
    shared: &'a Mutex<JobShared>,
    started: Instant,
}

impl Drop for IfPanicked<'_> {
    fn drop(&mut self) {
        let mut shared = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
        if shared.outcome.is_none() {
            shared.outcome = Some(Err("the job thread panicked".into()));
            shared.took = Some(self.started.elapsed());
        }
    }
}

/// The last job sent from the window (or refused at the yes).
struct Job {
    crate_name: String,
    title: String,
    started: Instant,
    not_sent: bool,
    /// The window has shown the job's end.
    end_shown: bool,
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<JobShared>>,
}

/// How many of the newest log lines, across all crates, the Logs page keeps.
const LOG_LINES_KEPT: usize = 5_000;

/// The most of a job's output the window shows: the end of it.
const OUTPUT_SHOWN: usize = 20_000;

impl Job {
    fn running(&self) -> bool {
        !self.not_sent
            && self
                .shared
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .outcome
                .is_none()
    }
}

/// `notes create shopping "eggs, milk"`: an argument with spaces or quotes is shown quoted.
fn title(name: &str, line: &[String]) -> String {
    let shown: Vec<String> = line
        .iter()
        .map(|a| {
            if a.is_empty() || a.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
                format!("{a:?}")
            } else {
                a.clone()
            }
        })
        .collect();
    format!("{name} {}", shown.join(" "))
}

fn elapsed(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s} s")
    } else {
        format!("{} m {} s", s / 60, s % 60)
    }
}

/// One crate, as its manifest describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct CrateInfo {
    pub name: String,
    pub description: String,
    pub group: String,
    pub listener: bool,
    pub takes: Vec<String>,
    pub gives: Vec<String>,
    pub uses: Vec<String>,
    pub commands: Vec<(String, String)>,
}

impl CrateInfo {
    /// Read a manifest. `None` if it has no name.
    pub fn from_manifest(manifest: &str) -> Option<Self> {
        let table: toml::Table = manifest.parse().ok()?;
        let text = |key: &str| {
            table
                .get(key)
                .and_then(toml::Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let list = |key: &str| -> Vec<String> {
            table
                .get(key)
                .and_then(toml::Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        let name = text("name");
        if name.is_empty() {
            return None;
        }
        let commands = table
            .get("commands")
            .and_then(toml::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|c| {
                        Some((
                            c.get("name")?.as_str()?.to_string(),
                            c.get("help")
                                .and_then(toml::Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            group: group_of(&name).to_string(),
            description: text("description"),
            listener: table
                .get("listener")
                .and_then(toml::Value::as_bool)
                .unwrap_or(false),
            takes: list("takes"),
            gives: list("gives"),
            uses: list("uses"),
            commands,
            name,
        })
    }
}

/// The folder a crate sits in under `crates/`, e.g. "planning".
pub fn group_of(name: &str) -> &'static str {
    GROUPS
        .iter()
        .find(|(n, _)| *n == name)
        .map_or("other", |(_, g)| g)
}

fn group_label(group: &str) -> String {
    let mut chars = group.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

fn hex(c: u32) -> Color {
    Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// 0 running, 1 stopped, 2 starting, 3 the status could not be read.
fn state_number(status: &Result<Status, String>) -> i32 {
    match status {
        Ok(Status::Running) => 0,
        Ok(Status::Stopped) => 1,
        Ok(Status::Starting) => 2,
        Err(_) => 3,
    }
}

struct State {
    backend: Arc<dyn Backend>,
    crates: Vec<CrateInfo>,
    status: Vec<Result<Status, String>>,
    palette: usize,
    dark: bool,
    cat: String,
    tab: i32,
    query: String,
    selected: String,
    favs: HashSet<String>,
    command: String,
    run_error: String,
    pending: Option<(String, Vec<String>)>,
    job: Option<Job>,
    page: String,
    log_level: i32,
    log_query: String,
    log_reader: logs::Reader,
    log_lines: Vec<logs::Line>,
}

impl State {
    fn start_job(&mut self, name: String, line: Vec<String>, approved: bool) {
        let job = Job {
            crate_name: name.clone(),
            title: title(&name, &line),
            started: Instant::now(),
            not_sent: false,
            end_shown: false,
            stop: Arc::new(AtomicBool::new(false)),
            shared: Arc::default(),
        };
        let backend = self.backend.clone();
        let stop = job.stop.clone();
        let shared = job.shared.clone();
        let started = job.started;
        std::thread::spawn(move || {
            let if_panicked = IfPanicked {
                shared: &shared,
                started,
            };
            let outcome = backend.run(&name, &line, approved, &stop, &mut |text| {
                shared
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push_line(text);
            });
            let mut shared = if_panicked
                .shared
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            shared.outcome = Some(outcome);
            shared.took = Some(if_panicked.started.elapsed());
        });
        self.job = Some(job);
    }

    fn refresh_status(&mut self) {
        self.status = self
            .crates
            .iter()
            .map(|c| self.backend.status(&c.name))
            .collect();
    }

    /// The crate's status, or `None` if there is no crate of that name.
    fn status_of(&self, name: &str) -> Option<&Result<Status, String>> {
        let index = self.crates.iter().position(|c| c.name == name)?;
        self.status.get(index)
    }

    fn read_logs(&mut self) {
        let names: Vec<String> = self.crates.iter().map(|c| c.name.clone()).collect();
        let install = self.backend.install_dir();
        self.log_lines = self.log_reader.newest(&install, &names, LOG_LINES_KEPT);
    }

    fn save(&self) {
        let saved = settings::Saved {
            palette: PALETTES[self.palette].name.to_string(),
            dark: self.dark,
            favourites: {
                let mut f: Vec<String> = self.favs.iter().cloned().collect();
                f.sort();
                f
            },
        };
        if let Err(error) = settings::save(&self.backend.install_dir().join("config.toml"), &saved)
        {
            eprintln!("gui: settings not saved: {error}");
        }
    }

    fn groups(&self) -> Vec<String> {
        let mut groups: Vec<String> = self.crates.iter().map(|c| c.group.clone()).collect();
        groups.sort();
        groups.dedup();
        groups
    }
}

fn tokens(t: &PaletteTokens) -> Tokens {
    Tokens {
        bg: hex(t.bg),
        surface: hex(t.surface),
        text: hex(t.text),
        muted: hex(t.muted),
        accent: hex(t.accent),
        on_accent: hex(t.on_accent),
        link: hex(t.link),
        border: hex(t.border),
        border_strong: hex(t.border_strong),
        orb1: hex(t.orb1),
        orb2: hex(t.orb2),
        orb3: hex(t.orb3),
        orb_alpha: t.orb_alpha,
    }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

/// The model to set, or `None` if `current` already holds exactly `items` (so a list keeps
/// its scroll position when nothing changed).
fn changed<T: Clone + PartialEq + 'static>(
    current: ModelRc<T>,
    items: Vec<T>,
) -> Option<ModelRc<T>> {
    use slint::Model;
    let same =
        current.row_count() == items.len() && current.iter().zip(&items).all(|(a, b)| a == *b);
    (!same).then(|| model(items))
}

fn refresh(ui: &AppWindow, s: &State) {
    let palette = &PALETTES[s.palette];
    ui.set_t(tokens(if s.dark {
        &palette.dark
    } else {
        &palette.light
    }));
    ui.set_palette(s.palette as i32);
    ui.set_dark(s.dark);
    let swatches = PALETTES
        .iter()
        .map(|p| {
            let pt = if s.dark { &p.dark } else { &p.light };
            Swatch {
                name: p.name.into(),
                bg: hex(pt.bg),
                border: hex(pt.border),
                accent: hex(pt.accent),
                orb: hex(pt.orb1),
            }
        })
        .collect();
    if let Some(m) = changed(ui.get_swatches(), swatches) {
        ui.set_swatches(m);
    }

    let mut cats = vec![
        SideItem {
            label: "★  Favourites".into(),
            count: s.favs.len() as i32,
            key: "fav".into(),
        },
        SideItem {
            label: "All crates".into(),
            count: s.crates.len() as i32,
            key: "all".into(),
        },
    ];
    for group in s.groups() {
        let count = s.crates.iter().filter(|c| c.group == group).count() as i32;
        cats.push(SideItem {
            label: group_label(&group).into(),
            count,
            key: group.into(),
        });
    }
    if let Some(m) = changed(ui.get_categories(), cats) {
        ui.set_categories(m);
    }
    ui.set_cat(s.cat.as_str().into());
    ui.set_title_text(match s.cat.as_str() {
        "fav" => "Favourites".into(),
        "all" => "Crates".into(),
        group => group_label(group).into(),
    });
    ui.set_tab(s.tab);
    ui.set_total(s.crates.len() as i32);
    ui.set_running(
        s.status
            .iter()
            .filter(|st| **st == Ok(Status::Running))
            .count() as i32,
    );
    ui.set_stopped(
        s.status
            .iter()
            .filter(|st| **st == Ok(Status::Stopped))
            .count() as i32,
    );

    let query = s.query.to_lowercase();
    let rows: Vec<CrateItem> = s
        .crates
        .iter()
        .zip(&s.status)
        .filter(|(c, _)| match s.cat.as_str() {
            "fav" => s.favs.contains(&c.name),
            "all" => true,
            group => c.group == group,
        })
        .filter(|(_, st)| match s.tab {
            1 => **st == Ok(Status::Running),
            2 => **st == Ok(Status::Stopped),
            _ => true,
        })
        .filter(|(c, _)| {
            query.is_empty()
                || c.name.contains(&query)
                || c.description.to_lowercase().contains(&query)
        })
        .map(|(c, st)| CrateItem {
            name: c.name.as_str().into(),
            desc: c.description.as_str().into(),
            initial: group_label(&c.group)
                .chars()
                .next()
                .unwrap_or('?')
                .to_string()
                .into(),
            state: state_number(st),
            error: st
                .as_ref()
                .err()
                .map(String::as_str)
                .unwrap_or_default()
                .into(),
            fav: s.favs.contains(&c.name),
        })
        .collect();
    if let Some(m) = changed(ui.get_crates(), rows) {
        ui.set_crates(m);
    }

    if let Some(c) = s.crates.iter().find(|c| c.name == s.selected) {
        ui.set_sel_name(c.name.as_str().into());
        ui.set_sel_desc(c.description.as_str().into());
        ui.set_sel_initial(
            group_label(&c.group)
                .chars()
                .next()
                .unwrap_or('?')
                .to_string()
                .into(),
        );
        ui.set_sel_group(group_label(&c.group).into());
        ui.set_sel_listener(c.listener);
        let status = s.status_of(&c.name);
        ui.set_sel_state(status.map_or(3, state_number));
        ui.set_sel_error(
            status
                .and_then(|st| st.as_ref().err().cloned())
                .unwrap_or_default()
                .into(),
        );
        ui.set_sel_takes(c.takes.join(", ").into());
        ui.set_sel_gives(c.gives.join(", ").into());
        ui.set_sel_uses(c.uses.join(", ").into());
        let cmds = c
            .commands
            .iter()
            .map(|(n, h)| Cmd {
                name: n.as_str().into(),
                line: SharedString::from(format!("au {} {n}", c.name)),
                help: h.as_str().into(),
            })
            .collect();
        if let Some(m) = changed(ui.get_sel_cmds(), cmds) {
            ui.set_sel_cmds(m);
        }
        let help = c
            .commands
            .iter()
            .find(|(n, _)| *n == s.command)
            .map_or("", |(_, h)| h.as_str());
        ui.set_args_hint(args::hint(&s.command, help).into());
    }
    ui.set_sel_cmd(s.command.as_str().into());
    ui.set_run_error(s.run_error.as_str().into());
    ui.set_confirm_open(s.pending.is_some());
    if let Some((name, line)) = &s.pending {
        ui.set_confirm_crate(name.as_str().into());
        ui.set_confirm_command(line.first().map_or("", String::as_str).into());
        ui.set_confirm_args(
            if line.len() > 1 {
                format!("{:?}", &line[1..])
            } else {
                "none".into()
            }
            .into(),
        );
    }
    refresh_job(ui, s);
    refresh_logs(ui, s);
}

fn refresh_logs(ui: &AppWindow, s: &State) {
    ui.set_page(s.page.as_str().into());
    ui.set_log_level(s.log_level);
    if s.page != "logs" {
        return;
    }
    let query = s.log_query.to_lowercase();
    let lines: Vec<LogItem> = s
        .log_lines
        .iter()
        .rev()
        .filter(|l| l.rank() >= s.log_level)
        .filter(|l| {
            query.is_empty() || l.name.contains(&query) || l.message.to_lowercase().contains(&query)
        })
        .map(|l| LogItem {
            time: l.time.as_str().into(),
            level: l.level.as_str().into(),
            rank: l.rank(),
            name: l.name.as_str().into(),
            message: l.message.as_str().into(),
        })
        .collect();
    ui.set_log_total(s.log_lines.len() as i32);
    if let Some(m) = changed(ui.get_log_lines(), lines) {
        ui.set_log_lines(m);
    }
}

fn refresh_job(ui: &AppWindow, s: &State) {
    let Some(job) = s.job.as_ref().filter(|j| j.crate_name == s.selected) else {
        ui.set_job_shown(false);
        ui.set_job_running(s.job.as_ref().is_some_and(Job::running));
        return;
    };
    let shared = job.shared.lock().unwrap_or_else(PoisonError::into_inner);
    let state = match (&shared.outcome, job.not_sent) {
        (_, true) => 3,
        (None, _) => 0,
        (Some(Ok(_)), _) => 1,
        (Some(Err(e)), _) if e == "stopped" => 4,
        (Some(Err(_)), _) => 2,
    };
    let mut output = shared.output.clone();
    let cut = shared.cut;
    let outcome = shared.outcome.clone();
    let took = if job.not_sent {
        Some(Duration::ZERO)
    } else {
        shared.took
    };
    drop(shared);
    if let Some(outcome) = outcome {
        match outcome {
            Ok(text) | Err(text) => output.push_str(&text),
        }
    }
    if keep_end(&mut output) || cut {
        output.insert(0, '…');
    }
    ui.set_job_shown(true);
    ui.set_job_title(job.title.as_str().into());
    ui.set_job_state(state);
    ui.set_job_elapsed(elapsed(took.unwrap_or_else(|| job.started.elapsed())).into());
    ui.set_job_output(output.into());
    ui.set_job_running(state == 0);
}

/// Open the window and run until it is closed. Every crate is started in the background first.
pub fn run(backend: Arc<dyn Backend>) -> Result<(), String> {
    let window = build(backend)?;
    window.run().map_err(|e| e.to_string())
}

/// The window with its state and callbacks wired, not shown yet.
pub fn build(backend: Arc<dyn Backend>) -> Result<Gui, String> {
    let mut crates: Vec<CrateInfo> = backend
        .manifests()
        .into_iter()
        .filter_map(CrateInfo::from_manifest)
        .collect();
    crates.sort_by(|a, b| a.name.cmp(&b.name));

    let starter = backend.clone();
    let names: Vec<String> = crates.iter().map(|c| c.name.clone()).collect();
    std::thread::spawn(move || {
        for name in names {
            if let Err(error) = starter.start(&name) {
                eprintln!("gui: could not start {name}: {error}");
            }
        }
    });

    let ui = AppWindow::new().map_err(|e| e.to_string())?;
    let selected = crates.first().map(|c| c.name.clone()).unwrap_or_default();
    let saved = settings::load(&backend.install_dir().join("config.toml"));
    let palette = PALETTES
        .iter()
        .position(|p| p.name == saved.palette)
        .unwrap_or(0);
    let state = Rc::new(RefCell::new(State {
        backend,
        crates,
        status: Vec::new(),
        palette,
        dark: saved.dark,
        cat: "all".into(),
        tab: 0,
        query: String::new(),
        selected,
        favs: saved.favourites.into_iter().collect(),
        command: String::new(),
        run_error: String::new(),
        pending: None,
        job: None,
        page: "crates".into(),
        log_level: 0,
        log_query: String::new(),
        log_reader: logs::Reader::default(),
        log_lines: Vec::new(),
    }));
    state.borrow_mut().refresh_status();
    refresh(&ui, &state.borrow());

    macro_rules! on {
        ($setter:ident, |$s:ident $(, $arg:ident)*| $body:block) => {{
            let weak = ui.as_weak();
            let state = state.clone();
            ui.$setter(move |$($arg),*| {
                {
                    let mut $s = state.borrow_mut();
                    $body
                }
                if let Some(ui) = weak.upgrade() {
                    refresh(&ui, &state.borrow());
                }
            });
        }};
    }
    on!(on_pick_cat, |s, key| {
        s.cat = key.to_string();
        s.page = "crates".into();
        s.pending = None;
    });
    on!(on_pick_tab, |s, tab| {
        s.tab = tab;
    });
    on!(on_query_changed, |s, query| {
        s.query = query.to_string();
    });
    on!(on_select, |s, name| {
        if s.selected != name.as_str() {
            s.selected = name.to_string();
            s.command.clear();
            s.run_error.clear();
            s.pending = None;
        }
    });
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_pick_cmd(move |command| {
            let mut s = state.borrow_mut();
            s.command = command.to_string();
            s.run_error.clear();
            s.pending = None;
            if let Some(ui) = weak.upgrade() {
                ui.set_args_text("".into());
                refresh(&ui, &s);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_run_clicked(move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut s = state.borrow_mut();
            if s.command.is_empty() || s.job.as_ref().is_some_and(Job::running) {
                return;
            }
            let checked = args::split(&ui.get_args_text()).and_then(|args| {
                let line: Vec<String> = std::iter::once(s.command.clone()).chain(args).collect();
                s.backend
                    .check(&s.selected, &line)
                    .map(|permanent| (line, permanent))
            });
            match checked {
                Ok((line, permanent)) => {
                    s.run_error.clear();
                    let name = s.selected.clone();
                    if permanent {
                        s.pending = Some((name, line));
                    } else {
                        s.start_job(name, line, false);
                    }
                }
                Err(error) => s.run_error = error,
            }
            refresh(&ui, &s);
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_confirm_no(move || {
            let mut s = state.borrow_mut();
            if let Some((name, line)) = s.pending.take() {
                s.job = Some(Job {
                    title: title(&name, &line),
                    crate_name: name,
                    started: Instant::now(),
                    not_sent: true,
                    end_shown: true,
                    stop: Arc::new(AtomicBool::new(false)),
                    shared: Arc::default(),
                });
            }
            if let Some(ui) = weak.upgrade() {
                refresh(&ui, &s);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_confirm_yes(move || {
            let mut s = state.borrow_mut();
            let Some((name, line)) = s.pending.take() else {
                return;
            };
            s.start_job(name, line, true);
            if let Some(ui) = weak.upgrade() {
                refresh(&ui, &s);
            }
        });
    }
    {
        let state = state.clone();
        ui.on_stop_job(move || {
            if let Some(job) = &state.borrow().job {
                job.stop.store(true, Ordering::Relaxed);
            }
        });
    }
    on!(on_fav, |s, name| {
        let name = name.to_string();
        if !s.favs.remove(&name) {
            s.favs.insert(name);
        }
        s.save();
    });
    on!(on_pick_page, |s, page| {
        s.page = page.to_string();
        s.pending = None;
        if s.page == "logs" {
            s.read_logs();
        }
    });
    on!(on_pick_log_level, |s, level| {
        s.log_level = level;
    });
    on!(on_log_query_changed, |s, query| {
        s.log_query = query.to_string();
    });
    on!(on_pick_palette, |s, i| {
        s.palette = (i as usize).min(PALETTES.len() - 1);
        s.save();
    });
    on!(on_set_dark, |s, dark| {
        s.dark = dark;
        s.save();
    });

    let weak = ui.as_weak();
    ui.on_toggle_sidebar(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_sidebar_open(!ui.get_sidebar_open());
        }
    });
    let weak = ui.as_weak();
    ui.on_toggle_settings(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_settings_open(!ui.get_settings_open());
        }
    });

    let timer = slint::Timer::default();
    let weak = ui.as_weak();
    let ticking = state.clone();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(2),
        move || {
            let mut s = ticking.borrow_mut();
            s.refresh_status();
            if s.page == "logs" {
                s.read_logs();
            }
            drop(s);
            if let Some(ui) = weak.upgrade() {
                refresh(&ui, &ticking.borrow());
            }
        },
    );

    let job_timer = slint::Timer::default();
    let weak = ui.as_weak();
    job_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(250),
        move || {
            let mut s = state.borrow_mut();
            let Some(job) = s.job.as_mut() else { return };
            if job.end_shown {
                return;
            }
            job.end_shown = !job.running();
            if let Some(ui) = weak.upgrade() {
                refresh_job(&ui, &s);
            }
        },
    );

    Ok(Gui {
        ui,
        _timers: [timer, job_timer],
    })
}

/// The built window. The status refresh and the job display run for as long as it lives.
pub struct Gui {
    ui: AppWindow,
    _timers: [slint::Timer; 2],
}

impl Gui {
    /// The window itself, for tests that press its buttons.
    pub fn window(&self) -> &AppWindow {
        &self.ui
    }

    pub fn show(&self) -> Result<(), String> {
        self.ui.show().map_err(|e| e.to_string())
    }

    pub fn run(&self) -> Result<(), String> {
        self.ui.run().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"
name = "notes"
description = "text you write → stored notes"
uses = []
takes = ["note to save"]
gives = ["stored notes"]
listener = false

[[commands]]
name = "create"
help = "Save a new note: create <title> <body>"
"#;

    #[test]
    fn manifest_becomes_crate_info() {
        let info = CrateInfo::from_manifest(MANIFEST).unwrap();
        assert_eq!(info.name, "notes");
        assert_eq!(info.group, "planning");
        assert_eq!(info.takes, ["note to save"]);
        assert_eq!(
            info.commands,
            [(
                "create".to_string(),
                "Save a new note: create <title> <body>".to_string()
            )]
        );
        assert!(!info.listener);
        assert!(CrateInfo::from_manifest("description = \"no name\"").is_none());
    }

    #[test]
    fn job_title_quotes_arguments_with_spaces() {
        let line = ["create", "shopping", "eggs, milk", ""].map(String::from);
        assert_eq!(
            title("notes", &line),
            "notes create shopping \"eggs, milk\" \"\""
        );
    }

    #[test]
    fn every_built_crate_has_a_group() {
        assert_eq!(group_of("downloader"), "network");
        assert_eq!(group_of("no-such-crate"), "other");
        assert!(GROUPS.len() > 40);
    }
}
