//! The GUI: a front end for `au`. Each button saves typing a command.
//!
//! The program hands it a [`Backend`]: the crates' manifests, their status and a way to start
//! them. Closing the window never stops a crate.

mod palettes;

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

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

fn state_number(status: Status) -> i32 {
    match status {
        Status::Running => 0,
        Status::Stopped => 1,
        Status::Starting => 2,
    }
}

struct State {
    backend: Arc<dyn Backend>,
    crates: Vec<CrateInfo>,
    status: Vec<Status>,
    palette: usize,
    dark: bool,
    cat: String,
    tab: i32,
    query: String,
    selected: String,
    favs: HashSet<String>,
}

impl State {
    fn refresh_status(&mut self) {
        self.status = self
            .crates
            .iter()
            .map(|c| self.backend.status(&c.name).unwrap_or(Status::Stopped))
            .collect();
    }

    fn status_of(&self, name: &str) -> Status {
        self.crates
            .iter()
            .position(|c| c.name == name)
            .and_then(|i| self.status.get(i).copied())
            .unwrap_or(Status::Stopped)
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

fn refresh(ui: &AppWindow, s: &State) {
    let palette = &PALETTES[s.palette];
    ui.set_t(tokens(if s.dark {
        &palette.dark
    } else {
        &palette.light
    }));
    ui.set_palette(s.palette as i32);
    ui.set_dark(s.dark);
    ui.set_swatches(model(
        PALETTES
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
            .collect(),
    ));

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
    ui.set_categories(model(cats));
    ui.set_cat(s.cat.as_str().into());
    ui.set_title_text(match s.cat.as_str() {
        "fav" => "Favourites".into(),
        "all" => "Crates".into(),
        group => group_label(group).into(),
    });
    ui.set_tab(s.tab);
    ui.set_total(s.crates.len() as i32);
    ui.set_running(s.status.iter().filter(|st| **st == Status::Running).count() as i32);
    ui.set_stopped(s.status.iter().filter(|st| **st == Status::Stopped).count() as i32);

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
            1 => **st == Status::Running,
            2 => **st == Status::Stopped,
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
            state: state_number(*st),
            fav: s.favs.contains(&c.name),
        })
        .collect();
    ui.set_crates(model(rows));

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
        ui.set_sel_state(state_number(s.status_of(&c.name)));
        ui.set_sel_takes(c.takes.join(", ").into());
        ui.set_sel_gives(c.gives.join(", ").into());
        ui.set_sel_uses(c.uses.join(", ").into());
        ui.set_sel_cmds(model(
            c.commands
                .iter()
                .map(|(n, h)| Cmd {
                    line: SharedString::from(format!("au {} {n}", c.name)),
                    help: h.as_str().into(),
                })
                .collect(),
        ));
    }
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
    let state = Rc::new(RefCell::new(State {
        backend,
        crates,
        status: Vec::new(),
        palette: 0,
        dark: true,
        cat: "all".into(),
        tab: 0,
        query: String::new(),
        selected,
        favs: HashSet::new(),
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
    });
    on!(on_pick_tab, |s, tab| {
        s.tab = tab;
    });
    on!(on_query_changed, |s, query| {
        s.query = query.to_string();
    });
    on!(on_select, |s, name| {
        s.selected = name.to_string();
    });
    on!(on_fav, |s, name| {
        let name = name.to_string();
        if !s.favs.remove(&name) {
            s.favs.insert(name);
        }
    });
    on!(on_pick_palette, |s, i| {
        s.palette = (i as usize).min(PALETTES.len() - 1);
    });
    on!(on_set_dark, |s, dark| {
        s.dark = dark;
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
            ticking.borrow_mut().refresh_status();
            if let Some(ui) = weak.upgrade() {
                refresh(&ui, &ticking.borrow());
            }
        },
    );

    Ok(Gui { ui, _timer: timer })
}

/// The built window. The status refresh runs for as long as it lives.
pub struct Gui {
    ui: AppWindow,
    _timer: slint::Timer,
}

impl Gui {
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
    fn every_built_crate_has_a_group() {
        assert_eq!(group_of("downloader"), "network");
        assert_eq!(group_of("no-such-crate"), "other");
        assert!(GROUPS.len() > 40);
    }
}
