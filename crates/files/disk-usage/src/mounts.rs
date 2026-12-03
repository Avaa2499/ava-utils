use super::{DriveFill, Error, Response, at, skip};
use au_core::Ctx;
use rustix::fs::{StatVfs, statvfs};
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

pub(super) type Table = BTreeMap<PathBuf, Vec<u8>>;

pub(super) fn read(
    path: &Path,
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
) -> Result<Table, Error> {
    let file = File::open(path).map_err(|error| at(path, error))?;
    let mut mounts = Table::new();
    for (line, record) in BufReader::new(file).split(b'\n').enumerate() {
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        let record = record.map_err(|error| at(path, error))?;
        let mut fields = record.split(|byte| *byte == b' ');
        let mount = fields.nth(4).and_then(mount_point);
        let kind = fields
            .find(|field| *field == b"-")
            .and_then(|_| fields.next());
        if let (Some(mount), Some(kind)) = (mount, kind.filter(|kind| !kind.is_empty())) {
            mounts.insert(mount, kind.to_vec());
        } else {
            skip(
                ctx,
                response,
                path,
                format!("invalid mount record on line {}", line + 1),
            );
        }
    }
    Ok(mounts)
}

fn mount_point(encoded: &[u8]) -> Option<PathBuf> {
    // mountinfo escapes spaces, tabs, newlines, and backslashes with octal digits.
    let mut decoded = Vec::with_capacity(encoded.len());
    let mut bytes = encoded.iter().copied();
    while let Some(byte) = bytes.next() {
        decoded.push(if byte == b'\\' {
            match (bytes.next()?, bytes.next()?, bytes.next()?) {
                (b'0', b'4', b'0') => b' ',
                (b'0', b'1', b'1') => b'\t',
                (b'0', b'1', b'2') => b'\n',
                (b'1', b'3', b'4') => b'\\',
                _ => return None,
            }
        } else {
            byte
        });
    }
    let path = PathBuf::from(OsString::from_vec(decoded));
    (path.is_absolute() && !encoded.contains(&0)).then_some(path)
}

pub(super) fn fill(mounts: Table, ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    let mut seen = HashSet::new();
    for (mount, kind) in mounts {
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        match statvfs(&mount) {
            Ok(stat) if stat.f_blocks == 0 => {}
            Ok(stat) => match capacity(mount.clone(), &stat) {
                Some(drive) => {
                    // A filesystem can be visible at several mount points.
                    if stat.f_fsid == 0 || seen.insert((kind, stat.f_fsid)) {
                        response.drives.push(drive);
                    }
                }
                None => skip(
                    ctx,
                    response,
                    &mount,
                    io::Error::other("invalid filesystem capacity"),
                ),
            },
            Err(error) => skip(ctx, response, &mount, error),
        }
    }
}

fn capacity(mount_point: PathBuf, stat: &StatVfs) -> Option<DriveFill> {
    Some(DriveFill {
        mount_point,
        total_bytes: stat.f_blocks.checked_mul(stat.f_frsize)?,
        used_bytes: stat
            .f_blocks
            .checked_sub(stat.f_bfree)?
            .checked_mul(stat.f_frsize)?,
        available_bytes: stat.f_bavail.checked_mul(stat.f_frsize)?,
    })
}
