use super::*;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;

#[derive(Default)]
pub(super) struct Storage {
    pub(super) size_bytes: Option<u64>,
    numbers: BTreeSet<(u64, u64)>,
}

fn device_number(text: &[u8]) -> Option<(u64, u64)> {
    let (major, minor) = std::str::from_utf8(text).ok()?.trim().split_once(':')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

pub(super) fn scan(
    device: &Path,
    sysfs: &Path,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) -> Storage {
    let mut storage = Storage::default();
    let result = (|| -> io::Result<()> {
        let device = device.canonicalize()?;
        let folder = sysfs.join("class/block");
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            // Linux can run without the block subsystem.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let mut total = Some(0_u64);
        let mut has_disk = false;
        for entry in entries {
            if ctx.stopping() {
                break;
            }
            ctx.progress();
            let result = (|| -> io::Result<()> {
                let path = entry?.path().canonicalize()?;
                if !path.starts_with(&device)
                    || path
                        .ancestors()
                        .take_while(|parent| *parent != device)
                        .any(|parent| parent.join("idVendor").is_file())
                {
                    return Ok(());
                }

                ctx.progress();
                let partition = path.join("partition").try_exists()?;
                if !partition {
                    has_disk = true;
                    let size = path.join("size");
                    ctx.progress();
                    let bytes = fs::read_to_string(&size).and_then(|text| {
                        text.trim()
                            .parse::<u64>()
                            .ok()
                            .and_then(|sectors| sectors.checked_mul(512))
                            .ok_or_else(|| {
                                io::Error::new(io::ErrorKind::InvalidData, "invalid sector count")
                            })
                    });
                    total = match bytes {
                        Ok(bytes) => total.and_then(|count| match count.checked_add(bytes) {
                            Some(sum) => Some(sum),
                            None => {
                                warn(ctx, warnings, "USB storage capacity exceeds u64".into());
                                None
                            }
                        }),
                        Err(error) => {
                            warn(
                                ctx,
                                warnings,
                                format!("Cannot read {}: {error}", size.display()),
                            );
                            None
                        }
                    };
                }

                let dev = path.join("dev");
                ctx.progress();
                match fs::read(&dev).and_then(|text| {
                    device_number(&text).ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "invalid device number")
                    })
                }) {
                    Ok(number) => {
                        storage.numbers.insert(number);
                    }
                    Err(error) => warn(
                        ctx,
                        warnings,
                        format!("Cannot read {}: {error}", dev.display()),
                    ),
                }
                Ok(())
            })();
            if let Err(error) = result {
                warn(
                    ctx,
                    warnings,
                    format!(
                        "Cannot inspect block entry in {}: {error}",
                        folder.display()
                    ),
                );
            }
        }
        if has_disk {
            storage.size_bytes = total;
        }
        Ok(())
    })();
    if let Err(error) = result {
        warn(
            ctx,
            warnings,
            format!("Cannot inspect storage for {}: {error}", device.display()),
        );
    }
    storage
}

impl Storage {
    pub(super) fn mount_paths(
        &self,
        mountinfo: &Path,
        ctx: &mut dyn Ctx<Response>,
        warnings: &mut Vec<String>,
    ) -> Vec<PathBuf> {
        if self.numbers.is_empty() {
            return Vec::new();
        }
        ctx.progress();
        let text = match fs::read(mountinfo) {
            Ok(text) => text,
            Err(error) => {
                warn(
                    ctx,
                    warnings,
                    format!("Cannot read {}: {error}", mountinfo.display()),
                );
                return Vec::new();
            }
        };
        if text.is_empty() {
            return Vec::new();
        }
        let mut paths = BTreeSet::new();
        for (index, line) in text
            .strip_suffix(b"\n")
            .unwrap_or(&text)
            .split(|byte| *byte == b'\n')
            .enumerate()
        {
            if ctx.stopping() {
                break;
            }
            ctx.progress();
            let mut fields = line.split(|byte| *byte == b' ');
            let number = fields.nth(2).and_then(device_number);
            match (number, fields.nth(1)) {
                (Some(number), Some(mount)) if mount.starts_with(b"/") => {
                    if self.numbers.contains(&number) {
                        paths.insert(unescape_mount_path(mount));
                    }
                }
                _ => warn(
                    ctx,
                    warnings,
                    format!("Skipped invalid {} line {}", mountinfo.display(), index + 1),
                ),
            }
        }
        paths.into_iter().collect()
    }
}

fn unescape_mount_path(mut input: &[u8]) -> PathBuf {
    let mut path = Vec::with_capacity(input.len());
    while let Some((&byte, rest)) = input.split_first() {
        if byte == b'\\' {
            let escaped = match rest.get(..3) {
                Some(b"040") => Some(b' '),
                Some(b"011") => Some(b'\t'),
                Some(b"012") => Some(b'\n'),
                Some(b"134") => Some(b'\\'),
                _ => None,
            };
            if let Some(decoded) = escaped {
                path.push(decoded);
                input = &rest[3..];
                continue;
            }
        }
        path.push(byte);
        input = rest;
    }
    OsString::from_vec(path).into()
}
