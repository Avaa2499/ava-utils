use std::fmt::Write;
use std::path::Path;

use au_core::Ctx;
use rusqlite::{Connection, OpenFlags};

use crate::{Response, Rpm};

pub(super) fn list(path: &Path, ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    if let Err(error) = read_db(path, ctx, response) {
        response.warn(ctx, path, error);
    }
}

fn read_db(
    path: &Path,
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
) -> rusqlite::Result<()> {
    // Keep SQLite's WAL snapshot and locking semantics, with no writes to its SHM file.
    let mut uri = String::from("file:");
    for &byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.') {
            uri.push(char::from(byte));
        } else {
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    uri.push_str("?readonly_shm=1");
    let db = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let mut query = db.prepare("SELECT hnum, blob FROM Packages ORDER BY hnum")?;
    let mut rows = query.query([])?;
    while !ctx.stopping() {
        let Some(row) = rows.next()? else {
            break;
        };
        ctx.progress();
        let id: i64 = row.get(0)?;
        match row.get_ref(1)?.as_blob().ok().and_then(parse_header) {
            Some(Header::Package(package)) => response.rpms.push(package),
            Some(Header::PublicKey) => {}
            None => response.warn(ctx, path, format!("Invalid RPM header in row {id}")),
        }
    }
    Ok(())
}

fn word(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?))
}

enum Header {
    Package(Rpm),
    PublicKey,
}

// RPM stores an index of 16-byte tag records followed by a shared data area.
fn parse_header(blob: &[u8]) -> Option<Header> {
    let count = word(blob)? as usize;
    let size = word(blob.get(4..)?)? as usize;
    let data_start = 8usize.checked_add(count.checked_mul(16)?)?;
    let (index, data) = blob.get(8..)?.split_at_checked(data_start - 8)?;
    if data.len() != size {
        return None;
    }

    let (mut name, mut arch, mut version, mut release) = (None, None, None, None);
    let mut epoch = 0;
    for entry in index.as_chunks::<16>().0 {
        let tag = word(entry)?;
        let target = match tag {
            1000 => &mut name,
            1001 => &mut version,
            1002 => &mut release,
            1022 => &mut arch,
            1003 => {
                if word(&entry[4..])? != 4 || word(&entry[12..])? != 1 {
                    return None;
                }
                epoch = word(data.get(word(&entry[8..])? as usize..)?)?;
                continue;
            }
            _ => continue,
        };
        if word(&entry[4..])? != 6 || word(&entry[12..])? != 1 {
            return None;
        }
        let text = data.get(word(&entry[8..])? as usize..)?;
        let end = text.iter().position(|&byte| byte == 0)?;
        if end == 0 {
            return None;
        }
        *target = Some(std::str::from_utf8(&text[..end]).ok()?.to_owned());
    }
    let name = name?;
    if name == "gpg-pubkey" && arch.is_none() {
        return Some(Header::PublicKey);
    }
    Some(Header::Package(Rpm {
        name,
        arch: arch?,
        epoch,
        version: version?,
        release: release?,
    }))
}
