//! The GUI's choices, kept in the `[gui]` section of `config.toml`. Only the GUI writes that
//! section; everything else in the file, comments included, is left as it is.

use std::path::Path;

use toml_edit::{Array, DocumentMut, Item, Table, value};

#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    pub palette: String,
    pub dark: bool,
    pub favourites: Vec<String>,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            palette: "Tidepool".into(),
            dark: true,
            favourites: Vec::new(),
        }
    }
}

/// The saved choices, or the defaults when the file or the section is missing or unreadable.
pub fn load(path: &Path) -> Saved {
    let mut saved = Saved::default();
    let Ok(text) = std::fs::read_to_string(path) else {
        return saved;
    };
    let Ok(doc) = text.parse::<DocumentMut>() else {
        return saved;
    };
    let Some(gui) = doc.get("gui").and_then(Item::as_table) else {
        return saved;
    };
    if let Some(palette) = gui.get("palette").and_then(Item::as_str) {
        saved.palette = palette.to_string();
    }
    if let Some(dark) = gui.get("dark").and_then(Item::as_bool) {
        saved.dark = dark;
    }
    if let Some(list) = gui.get("favourites").and_then(Item::as_array) {
        saved.favourites = list
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
    }
    saved
}

/// Write the choices into `[gui]`. The file is replaced in one step (written beside it, then
/// renamed), so a crash never leaves half a file.
pub fn save(path: &Path, saved: &Saved) -> Result<(), String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut doc: DocumentMut = text.parse().map_err(|e| {
        format!(
            "{} could not be read, so it was not changed: {e}",
            path.display()
        )
    })?;
    if !doc.contains_table("gui") {
        doc.insert("gui", Item::Table(Table::new()));
    }
    let gui = doc["gui"]
        .as_table_mut()
        .ok_or("[gui] in config.toml is not a table")?;
    gui["palette"] = value(saved.palette.as_str());
    gui["dark"] = value(saved.dark);
    let mut favourites = Array::new();
    for name in &saved.favourites {
        favourites.push(name.as_str());
    }
    gui["favourites"] = value(favourites);

    let dir = path.parent().ok_or("config.toml has no folder")?;
    let temp = dir.join(format!(".config.toml.tmp-{}", std::process::id()));
    std::fs::write(&temp, doc.to_string()).map_err(|e| format!("{}: {e}", temp.display()))?;
    std::fs::rename(&temp, path).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("au-gui-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("config.toml")
    }

    #[test]
    fn missing_file_gives_defaults_and_save_creates_it() {
        let path = scratch("new");
        assert_eq!(load(&path), Saved::default());
        let saved = Saved {
            palette: "Hearth".into(),
            dark: false,
            favourites: vec!["notes".into()],
        };
        save(&path, &saved).unwrap();
        assert_eq!(load(&path), saved);
    }

    #[test]
    fn other_sections_and_comments_are_kept() {
        let path = scratch("keep");
        std::fs::write(
            &path,
            "# mine\nsize_limit = 1024\n\n[notes]\nfolder = \"~/Notes\" # here\n",
        )
        .unwrap();
        save(&path, &Saved::default()).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# mine\nsize_limit = 1024"), "{text}");
        assert!(text.contains("folder = \"~/Notes\" # here"), "{text}");
        assert!(text.contains("[gui]"), "{text}");
        assert_eq!(load(&path), Saved::default());
    }

    #[test]
    fn unreadable_file_is_not_overwritten() {
        let path = scratch("bad");
        std::fs::write(&path, "[[[").unwrap();
        assert!(save(&path, &Saved::default()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[[[");
    }
}
