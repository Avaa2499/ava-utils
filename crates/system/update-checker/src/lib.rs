//! Query available RPM and Flatpak updates.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Check,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub rpms: Vec<RpmUpdate>,
    pub flatpaks: Vec<FlatpakUpdate>,
    pub unreadable: Vec<Unreadable>,
    pub stopped: bool,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RpmUpdate {
    pub name: String,
    pub arch: String,
    /// Target epoch, version and release in RPM format.
    pub evr: String,
    /// None when the security query was incomplete.
    pub security: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Installation {
    System,
    User,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FlatpakUpdate {
    pub installation: Installation,
    pub reference: String,
    /// Target commit prefix reported by Flatpak.
    pub commit: String,
    /// Flatpak remote metadata does not classify security fixes.
    pub security: Option<bool>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unreadable {
    pub source: String,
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

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let mut response = Response::default();
    clean_temps(ctx, &mut response);
    match request {
        Request::Check => {
            let dnf = path_setting(ctx, "dnf_path", "/usr/bin/dnf")?;
            let flatpak = path_setting(ctx, "flatpak_path", "/usr/bin/flatpak")?;
            check_rpms(&dnf, ctx, &mut response);
            check_flatpaks(&flatpak, ctx, &mut response);
        }
    }
    response.stopped = ctx.stopping();
    Ok(response)
}

fn path_setting(
    ctx: &dyn Ctx<Response>,
    name: &'static str,
    default: &str,
) -> Result<PathBuf, Error> {
    let value = ctx.setting(name).unwrap_or_else(|| default.into());
    let path = PathBuf::from(&value);
    if !path.is_absolute() || value.contains('\0') {
        return Err(Error::InvalidPathSetting(name));
    }
    Ok(path)
}

impl Response {
    fn warn(&mut self, ctx: &mut dyn Ctx<Self>, source: &str, error: impl fmt::Display) {
        let error = error.to_string();
        ctx.log(Level::Yellow, &format!("{source}: {error}"));
        self.unreadable.push(Unreadable {
            source: source.into(),
            error,
        });
    }
}

fn query(
    path: &Path,
    args: &[&str],
    source: &str,
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
) -> Option<String> {
    if ctx.stopping() {
        return None;
    }
    let output = Command::new(path)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output();
    ctx.progress();
    let output = match output {
        Ok(output) => output,
        Err(error) => {
            response.warn(ctx, source, format_args!("{}: {error}", path.display()));
            return None;
        }
    };
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        response.warn(
            ctx,
            source,
            format_args!("{}: {}", output.status, stderr.trim()),
        );
        return None;
    }
    match String::from_utf8(output.stdout) {
        Ok(stdout) => {
            if !stderr.trim().is_empty() {
                // DNF can report repository errors alongside partial results.
                response.warn(ctx, source, stderr.trim());
            }
            Some(stdout)
        }
        Err(error) => {
            response.warn(ctx, source, error);
            None
        }
    }
}

fn check_rpms(path: &Path, ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    let args = [
        "-q",
        "--setopt=skip_if_unavailable=False",
        "repoquery",
        "--upgrades",
        "--latest-limit=1",
        "--queryformat=%{name} %{arch} %{evr}",
    ];
    let Some(upgrades) = query(path, &args, "dnf", ctx, response) else {
        return;
    };
    let upgrades = rpm_rows(&upgrades, "dnf", ctx, response);
    if upgrades.is_empty() {
        return;
    }
    let warning_count = response.unreadable.len();
    let security = query(
        path,
        &[
            "-q",
            "--setopt=skip_if_unavailable=False",
            "advisory",
            "list",
            "--updates",
            "--security",
            "--json",
        ],
        "dnf security",
        ctx,
        response,
    )
    .map(|output| security_packages(&output, ctx, response));
    let security_complete = response.unreadable.len() == warning_count && !ctx.stopping();
    // The latest upgrade also carries fixes from earlier pending security builds.
    response.rpms = upgrades
        .into_iter()
        .map(|(name, arch, evr)| RpmUpdate {
            security: security.as_ref().and_then(|keys| {
                let found = keys.contains(&(name.to_owned(), arch.to_owned()));
                (found || security_complete).then_some(found)
            }),
            name: name.into(),
            arch: arch.into(),
            evr: evr.into(),
        })
        .collect();
}

#[derive(Deserialize)]
struct Advisory {
    nevra: String,
}

fn security_packages(
    output: &str,
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
) -> BTreeSet<(String, String)> {
    let advisories = match serde_json::from_str::<Vec<Advisory>>(output) {
        Ok(advisories) => advisories,
        Err(error) => {
            response.warn(ctx, "dnf security", error);
            return BTreeSet::new();
        }
    };
    let mut packages = BTreeSet::new();
    for advisory in advisories {
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        // Split name-epoch:version-release.arch from the right. Names can contain hyphens.
        if let Some((nvr, arch)) = advisory.nevra.rsplit_once('.')
            && let Some(name) = nvr.rsplitn(3, '-').nth(2)
            && !name.is_empty()
            && !arch.is_empty()
        {
            packages.insert((name.into(), arch.into()));
        } else {
            response.warn(
                ctx,
                "dnf security",
                format_args!("invalid NEVRA {:?}", advisory.nevra),
            );
        }
    }
    packages
}

fn rpm_rows<'a>(
    output: &'a str,
    source: &str,
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
) -> BTreeSet<(&'a str, &'a str, &'a str)> {
    let mut rows = BTreeSet::new();
    for line in output.lines().filter(|line| !line.trim().is_empty()) {
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        let mut fields = line.split_whitespace();
        match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some(name), Some(arch), Some(evr), None) => {
                rows.insert((name, arch, evr));
            }
            _ => response.warn(ctx, source, format_args!("invalid RPM row {line:?}")),
        }
    }
    rows
}

fn check_flatpaks(path: &Path, ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    for (installation, flag, source) in [
        (Installation::System, "--system", "flatpak system"),
        (Installation::User, "--user", "flatpak user"),
    ] {
        let args = [
            "remote-ls",
            flag,
            "--updates",
            "--all",
            "--arch=*",
            "--columns=ref,commit",
        ];
        let Some(output) = query(path, &args, source, ctx, response) else {
            continue;
        };
        for line in output.lines().filter(|line| !line.trim().is_empty()) {
            if ctx.stopping() {
                break;
            }
            ctx.progress();
            if let Some((reference, commit)) = flatpak_row(line) {
                response.flatpaks.push(FlatpakUpdate {
                    installation,
                    reference: reference.into(),
                    commit: commit.into(),
                    security: None,
                });
            } else {
                response.warn(ctx, source, format_args!("invalid Flatpak row {line:?}"));
            }
        }
    }
    response.flatpaks.sort_unstable();
    response.flatpaks.dedup();
}

fn flatpak_row(line: &str) -> Option<(&str, &str)> {
    let mut fields = line.split_whitespace();
    let reference = fields.next()?;
    let commit = fields.next()?;
    let mut parts = reference.split('/');
    match (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) {
        (Some("app" | "runtime"), Some(id), Some(arch), Some(branch), None)
            if !id.is_empty()
                && !arch.is_empty()
                && !branch.is_empty()
                && fields.next().is_none() =>
        {
            Some((reference, commit))
        }
        _ => None,
    }
}

fn clean_temps(ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    let dir = ctx.data_dir().to_path_buf();
    let now = SystemTime::now();
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) => {
            response.warn(ctx, "data folder", error);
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
                response.warn(ctx, "data folder", error);
                continue;
            }
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let is_temp = name
            .strip_prefix('.')
            .and_then(|name| name.split_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
        if !is_temp {
            continue;
        }
        let result = (|| {
            let meta = fs::symlink_metadata(entry.path())?;
            let old = now
                .duration_since(meta.modified()?)
                .is_ok_and(|age| age > Duration::from_secs(3600));
            if meta.is_file() && old {
                fs::remove_file(entry.path())?;
                ctx.log(Level::Info, &format!("Removed old temp file {name:?}"));
            }
            Ok::<_, std::io::Error>(())
        })();
        if let Err(error) = result
            && error.kind() != std::io::ErrorKind::NotFound
        {
            response.warn(ctx, &name, error);
        }
    }
}
