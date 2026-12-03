//! Read installed package versions from Fedora RPM and Flatpak databases.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use au_core::{Ctx, Level};

mod flatpak;
mod rpm;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    List,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub rpms: Vec<Rpm>,
    pub flatpaks: Vec<Flatpak>,
    pub unreadable: Vec<Unreadable>,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Rpm {
    pub name: String,
    pub arch: String,
    pub epoch: u32,
    pub version: String,
    pub release: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Installation {
    System,
    User,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum FlatpakKind {
    App,
    Runtime,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Flatpak {
    pub name: String,
    pub arch: String,
    pub branch: String,
    pub installation: Installation,
    pub kind: FlatpakKind,
    /// AppStream version, when the deployment records one.
    pub version: Option<String>,
    pub commit: String,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Unreadable {
    pub path: PathBuf,
    pub error: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidPathSetting(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPathSetting(name) => write!(f, "{name} must be an absolute path"),
        }
    }
}

impl std::error::Error for Error {}

impl Response {
    fn warn(&mut self, ctx: &mut dyn Ctx<Self>, path: &Path, error: impl fmt::Display) {
        let error = error.to_string();
        ctx.log(
            Level::Yellow,
            &format!("Cannot read or process {path:?}: {error}"),
        );
        self.unreadable.push(Unreadable {
            path: path.into(),
            error,
        });
    }
}

fn path_setting(name: &'static str, value: &str) -> Result<PathBuf, Error> {
    let path = PathBuf::from(value);
    if !path.is_absolute() || value.contains('\0') {
        return Err(Error::InvalidPathSetting(name));
    }
    Ok(path)
}

fn default_user_dir() -> Option<PathBuf> {
    let absolute_env = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    absolute_env("XDG_DATA_HOME")
        .or_else(|| absolute_env("HOME").map(|home| home.join(".local/share")))
        .map(|base| base.join("flatpak"))
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let mut response = Response::default();
    clean_temps(ctx, &mut response);
    match request {
        Request::List => {
            let rpm_db = path_setting(
                "rpm_db",
                &ctx.setting("rpm_db")
                    .unwrap_or_else(|| "/usr/lib/sysimage/rpm/rpmdb.sqlite".into()),
            )?;
            let system = path_setting(
                "flatpak_system_dir",
                &ctx.setting("flatpak_system_dir")
                    .unwrap_or_else(|| "/var/lib/flatpak".into()),
            )?;
            let user = match ctx.setting("flatpak_user_dir").as_deref() {
                None | Some("auto") => default_user_dir(),
                Some(path) => Some(path_setting("flatpak_user_dir", path)?),
            };

            if !ctx.stopping() {
                rpm::list(&rpm_db, ctx, &mut response);
            }
            flatpak::list(&system, Installation::System, ctx, &mut response);
            if let Some(user) = user {
                flatpak::list(&user, Installation::User, ctx, &mut response);
            }
        }
    }
    response.rpms.sort_unstable();
    response.flatpaks.sort_unstable();
    response.unreadable.sort_unstable();
    Ok(response)
}

fn clean_temps(ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    let dir = ctx.data_dir().to_path_buf();
    let now = SystemTime::now();
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) => {
            response.warn(ctx, &dir, error);
            return;
        }
    };
    for entry in entries {
        if ctx.stopping() {
            return;
        }
        ctx.progress();
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                response.warn(ctx, &dir, error);
                continue;
            }
        };
        let name = entry.file_name();
        if !name
            .to_str()
            .and_then(|name| name.strip_prefix('.'))
            .and_then(|name| name.split_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty())
        {
            continue;
        }
        let path = entry.path();
        let remove = || -> io::Result<bool> {
            let metadata = entry.metadata()?;
            if metadata.is_file()
                && now
                    .duration_since(metadata.modified()?)
                    .is_ok_and(|age| age > Duration::from_secs(3600))
            {
                fs::remove_file(&path)?;
                return Ok(true);
            }
            Ok(false)
        };
        match remove() {
            Ok(true) => ctx.log(Level::Info, &format!("Removed old temp file {path:?}")),
            Ok(false) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => response.warn(ctx, &path, error),
        }
    }
}
