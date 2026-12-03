use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Component, Path};

use au_core::Ctx;
use zgvariant::serialized::{Context, Data};
use zgvariant::{LE, Variant};

use crate::{Flatpak, FlatpakKind, Installation, Response};

pub(super) fn list(
    root: &Path,
    installation: Installation,
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
) {
    for (folder, kind) in [("app", FlatpakKind::App), ("runtime", FlatpakKind::Runtime)] {
        let mut scan = Scan {
            installation,
            kind,
            ctx,
            response,
        };
        scan.walk(&root.join(folder), &mut Vec::new());
    }
}

struct Scan<'a> {
    installation: Installation,
    kind: FlatpakKind,
    ctx: &'a mut dyn Ctx<Response>,
    response: &'a mut Response,
}

impl Scan<'_> {
    fn walk(&mut self, dir: &Path, parts: &mut Vec<String>) {
        if self.ctx.stopping() {
            return;
        }
        if let [name, arch, branch] = parts.as_slice() {
            self.read_branch(dir, name, arch, branch);
            return;
        }

        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            // A Flatpak installation with no apps or runtimes has no such directory.
            Err(error) if error.kind() == io::ErrorKind::NotFound && parts.is_empty() => return,
            Err(error) => {
                self.response.warn(self.ctx, dir, error);
                return;
            }
        };
        for entry in entries {
            if self.ctx.stopping() {
                return;
            }
            self.ctx.progress();
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    self.response.warn(self.ctx, dir, error);
                    continue;
                }
            };
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {}
                Ok(_) => continue,
                Err(error) => {
                    self.response.warn(self.ctx, &entry.path(), error);
                    continue;
                }
            }
            let Ok(name) = entry.file_name().into_string() else {
                self.response
                    .warn(self.ctx, &entry.path(), "Invalid UTF-8 in Flatpak ref");
                continue;
            };
            parts.push(name);
            self.walk(&entry.path(), parts);
            parts.pop();
        }
    }

    fn read_branch(&mut self, dir: &Path, name: &str, arch: &str, branch: &str) {
        let active = dir.join("active");
        let target = match fs::read_link(&active) {
            Ok(target) => target,
            // A staged or old checkout without an active link is not installed.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => {
                self.response.warn(self.ctx, &active, error);
                return;
            }
        };
        if !matches!(
            target.components().collect::<Vec<_>>().as_slice(),
            [Component::Normal(_)]
        ) {
            self.response
                .warn(self.ctx, &active, "Expected a deployment in this branch");
            return;
        }

        let deploy = dir.join(target).join("deploy");
        self.ctx.progress();
        match fs::read(&deploy).and_then(|bytes| read_deploy(&bytes)) {
            Ok((commit, version)) => self.response.flatpaks.push(Flatpak {
                name: name.into(),
                arch: arch.into(),
                branch: branch.into(),
                installation: self.installation,
                kind: self.kind,
                version,
                commit,
            }),
            Err(error) => self.response.warn(self.ctx, &deploy, error),
        }
    }
}

fn read_deploy(bytes: &[u8]) -> io::Result<(String, Option<String>)> {
    // Flatpak deploy data is GVariant (ssasta{sv}).
    type Deploy<'a> = (
        &'a str,
        String,
        Vec<&'a str>,
        u64,
        HashMap<&'a str, Variant<'a>>,
    );
    let data = Data::new(bytes, Context::new(LE, 0));
    let ((_, commit, _, _, metadata), used) = data
        .deserialize::<Deploy<'_>>()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if used != bytes.len() || commit.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid Flatpak deployment",
        ));
    }
    let version = match metadata.get("appdata-version") {
        Some(Variant::Str(version)) => {
            Some(version.to_string()).filter(|version| !version.is_empty())
        }
        Some(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid Flatpak version",
            ));
        }
        None => None,
    };
    Ok((commit, version))
}
