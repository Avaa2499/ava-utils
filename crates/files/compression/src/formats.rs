use super::*;
use flate2::{Compression, read::MultiGzDecoder, write::GzEncoder};
use ruzstd::decoding::errors::{FrameDecoderError, ReadFrameHeaderError};
use ruzstd::{decoding::StreamingDecoder, encoding};
use sevenz_rust2::{ArchiveEntry, ArchiveReader, ArchiveWriter, Password};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use zip::write::SimpleFileOptions;

fn archive_error(error: impl fmt::Display) -> Error {
    Error::Archive(error.to_string())
}

fn stopped<T>(result: Result<T, Error>, ctx: &dyn Ctx<Response>) -> Result<T, Error> {
    check_stop(ctx)?;
    result
}

// Cap individual reads so archive libraries that copy a whole entry still report progress.
struct Tracked<'a, R> {
    reader: R,
    ctx: &'a mut dyn Ctx<Response>,
}

impl<R: Read> Read for Tracked<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        check_stop(self.ctx).map_err(io::Error::other)?;
        let len = buf.len().min(64 * 1024);
        let read = self.reader.read(&mut buf[..len])?;
        if read > 0 {
            self.ctx.progress();
        }
        Ok(read)
    }
}

const FREE_STEP: u64 = 16 * 1024 * 1024;

// Stops writing when the disk that holds the unpack folder has less than the
// configured free space. It checks before the first write of an entry and then
// every 16 MiB written.
struct Space<'a, W> {
    inner: W,
    folder: &'a Path,
    min_free_mib: u64,
    written: u64,
    next_check: u64,
    low_space: bool,
}

impl<'a, W: Write> Space<'a, W> {
    fn new(inner: W, folder: &'a Path, min_free_mib: u64) -> Result<Self, Error> {
        let space = Self {
            inner,
            folder,
            min_free_mib,
            written: 0,
            next_check: FREE_STEP,
            low_space: false,
        };
        if !space.has_room()? {
            return Err(Error::LowSpace(min_free_mib));
        }
        Ok(space)
    }

    fn has_room(&self) -> Result<bool, Error> {
        let stats = rustix::fs::statvfs(self.folder).map_err(io::Error::from)?;
        let free = u128::from(stats.f_bavail) * u128::from(stats.f_frsize);
        Ok(free >= u128::from(self.min_free_mib) * 1024 * 1024)
    }
}

impl<W: Write> Write for Space<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.written = self.written.saturating_add(written as u64);
        if self.written >= self.next_check {
            self.next_check = self.written.saturating_add(FREE_STEP);
            if !self.has_room().map_err(io::Error::other)? {
                self.low_space = true;
                return Err(io::Error::other("not enough free space"));
            }
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn safe_path(name: &str) -> Result<PathBuf, Error> {
    if name.starts_with('/')
        || name.contains(['\\', ':', '\0'])
        || name.split('/').any(|part| part == "..")
        || name.is_empty()
    {
        return Err(Error::UnsafeEntry(name.into()));
    }
    Ok(name
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect())
}

struct Inspection<'a> {
    folder: Option<&'a Path>,
    min_free_mib: u64,
    entries: Vec<Entry>,
    skipped: Vec<Skipped>,
    ctx: &'a mut dyn Ctx<Response>,
}

impl Inspection<'_> {
    fn metadata(&mut self, entry: Entry) -> Result<(), Error> {
        check_stop(self.ctx)?;
        self.ctx.progress();
        self.entries.push(entry);
        Ok(())
    }

    fn visit(&mut self, entry: Entry, reader: &mut dyn Read) -> Result<(), Error> {
        check_stop(self.ctx)?;
        self.ctx.progress();
        let Some(folder) = self.folder else {
            self.entries.push(entry);
            return Ok(());
        };
        let relative = safe_path(&entry.name)?;
        let target = folder.join(&relative);
        match entry.kind {
            EntryKind::Directory => fs::create_dir_all(target)?,
            EntryKind::Other => {
                self.skipped
                    .push(skip(&relative, "unsupported archive entry type", self.ctx))
            }
            EntryKind::File => {
                if relative.as_os_str().is_empty() {
                    return Err(Error::UnsafeEntry(entry.name));
                }
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                // Only this job can see the private staging directory. The entire tree
                // becomes visible in a single rename after every file has been synced.
                let mut file = File::create_new(target)?;
                let size = {
                    let mut space = Space::new(&mut file, folder, self.min_free_mib)?;
                    let copied = io::copy(
                        &mut Tracked {
                            reader,
                            ctx: self.ctx,
                        },
                        &mut space,
                    );
                    if space.low_space {
                        return Err(Error::LowSpace(self.min_free_mib));
                    }
                    copied?
                };
                if size != entry.size {
                    return Err(archive_error("entry size does not match its header"));
                }
                file.sync_all()?;
            }
        }
        Ok(())
    }
}

pub(super) fn inspect(
    path: &Path,
    folder: Option<&Path>,
    min_free_mib: u64,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(Vec<Entry>, Vec<Skipped>), Error> {
    let format = Format::at(path)?;
    check_stop(ctx)?;
    let file = open_file(path)?;
    let mut inspection = Inspection {
        folder,
        min_free_mib,
        entries: Vec::new(),
        skipped: Vec::new(),
        ctx,
    };
    let result = match format {
        Format::Zip => inspect_zip(file, &mut inspection),
        Format::Tar => inspect_tar(file, &mut inspection),
        Format::TarGz => inspect_tar(MultiGzDecoder::new(file), &mut inspection),
        Format::SevenZip => inspect_seven_zip(file, &mut inspection),
        Format::Zst => inspect_zst(file, path, &mut inspection),
    };
    stopped(result, inspection.ctx)?;
    Ok((inspection.entries, inspection.skipped))
}

fn inspect_zip(file: File, inspection: &mut Inspection<'_>) -> Result<(), Error> {
    let mut archive = zip::ZipArchive::new(file).map_err(archive_error)?;
    for index in 0..archive.len() {
        check_stop(inspection.ctx)?;
        let raw = archive.by_index_raw(index).map_err(archive_error)?;
        let kind = match (raw.is_dir(), raw.unix_mode().map(|mode| mode & 0o170000)) {
            (_, Some(mode)) if !matches!(mode, 0 | 0o040000 | 0o100000) => EntryKind::Other,
            (true, _) | (_, Some(0o040000)) => EntryKind::Directory,
            _ => EntryKind::File,
        };
        let entry = Entry {
            name: raw.name().into(),
            size: raw.size(),
            kind,
        };
        drop(raw);
        if inspection.folder.is_some() && kind == EntryKind::File {
            // Validate before opening the decoder for this member.
            safe_path(&entry.name)?;
            let member = archive.by_index(index).map_err(archive_error)?;
            let size = entry.size;
            inspection.visit(entry, &mut member.take(size.saturating_add(1)))?;
        } else {
            inspection.visit(entry, &mut io::empty())?;
        }
    }
    Ok(())
}

fn inspect_tar(reader: impl Read, inspection: &mut Inspection<'_>) -> Result<(), Error> {
    let mut archive = tar::Archive::new(reader);
    for member in archive.entries()? {
        let mut member = member?;
        let name = String::from_utf8(member.path_bytes().into_owned())
            .map_err(|_| archive_error("tar entry name is not UTF-8"))?;
        let entry_type = member.header().entry_type();
        let kind = if entry_type.is_dir() {
            EntryKind::Directory
        } else if entry_type.is_file() || entry_type.is_gnu_sparse() {
            EntryKind::File
        } else {
            EntryKind::Other
        };
        let entry = Entry {
            name,
            size: member.size(),
            kind,
        };
        let size = entry.size;
        inspection.visit(entry, &mut member)?;
        if (inspection.folder.is_none() || kind != EntryKind::File)
            && io::copy(
                &mut Tracked {
                    reader: member,
                    ctx: inspection.ctx,
                },
                &mut io::sink(),
            )? != size
        {
            return Err(archive_error("entry size does not match its header"));
        }
    }
    // Read through the end of the stream so the gzip decoder checks its trailer.
    io::copy(
        &mut Tracked {
            reader: archive.into_inner(),
            ctx: inspection.ctx,
        },
        &mut io::sink(),
    )?;
    Ok(())
}

fn seven_entry(member: &ArchiveEntry) -> Entry {
    // 7z can store a Unix mode in the upper half of its Windows attributes.
    let mode = (member.windows_attributes >> 16) & 0o170000;
    let kind = if member.is_anti_item
        || member.windows_attributes & 0x400 != 0
        || !matches!(mode, 0 | 0o040000 | 0o100000)
    {
        EntryKind::Other
    } else if member.is_directory {
        EntryKind::Directory
    } else {
        EntryKind::File
    };
    Entry {
        name: member.name.clone(),
        size: member.size,
        kind,
    }
}

fn inspect_seven_zip(file: File, inspection: &mut Inspection<'_>) -> Result<(), Error> {
    let mut archive = ArchiveReader::new(file, Password::empty()).map_err(archive_error)?;
    if inspection.folder.is_none() {
        for member in &archive.archive().files {
            inspection.metadata(seven_entry(member))?;
        }
        return Ok(());
    }
    let mut error = None;
    let result = archive.for_each_entries(|member, reader| {
        let entry = seven_entry(member);
        let kind = entry.kind;
        let result = inspection.visit(entry, reader).and_then(|()| {
            if kind != EntryKind::File {
                io::copy(
                    &mut Tracked {
                        reader,
                        ctx: inspection.ctx,
                    },
                    &mut io::sink(),
                )?;
            }
            Ok(())
        });
        if let Err(failure) = result {
            error = Some(failure);
            return Err(io::Error::other("cannot extract 7z entry").into());
        }
        Ok(true)
    });
    if let Some(error) = error {
        return Err(error);
    }
    result.map_err(archive_error)
}

fn inspect_zst(file: File, path: &Path, inspection: &mut Inspection<'_>) -> Result<(), Error> {
    let name = path
        .file_stem()
        .and_then(|name| name.to_str())
        .ok_or(Error::InvalidInput("zst archive needs a UTF-8 file name"))?;
    let mut source = BufReader::new(file);
    let size = if let Some(folder) = inspection.folder {
        let relative = safe_path(name)?;
        if relative.as_os_str().is_empty() {
            return Err(Error::UnsafeEntry(name.into()));
        }
        let mut output = File::create_new(folder.join(relative))?;
        let size = {
            let mut space = Space::new(&mut output, folder, inspection.min_free_mib)?;
            let decoded = decode_zst(&mut source, &mut space, inspection.ctx);
            if space.low_space {
                return Err(Error::LowSpace(inspection.min_free_mib));
            }
            decoded?
        };
        output.sync_all()?;
        size
    } else {
        decode_zst(&mut source, &mut io::sink(), inspection.ctx)?
    };
    inspection.metadata(Entry {
        name: name.into(),
        size,
        kind: EntryKind::File,
    })
}

fn decode_zst(
    source: &mut impl BufRead,
    output: &mut dyn Write,
    ctx: &mut dyn Ctx<Response>,
) -> Result<u64, Error> {
    let mut size = 0_u64;
    let mut saw_frame = false;
    while !source.fill_buf()?.is_empty() {
        check_stop(ctx)?;
        let mut decoder = match StreamingDecoder::new(&mut *source) {
            Ok(decoder) => decoder,
            Err(FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame {
                length,
                ..
            })) => {
                let reader = source.take(u64::from(length));
                if io::copy(&mut Tracked { reader, ctx }, &mut io::sink())? != u64::from(length) {
                    return Err(archive_error("truncated zst skippable frame"));
                }
                saw_frame = true;
                continue;
            }
            Err(error) => return Err(archive_error(error)),
        };
        let count = io::copy(
            &mut Tracked {
                reader: &mut decoder,
                ctx,
            },
            output,
        )?;
        if decoder
            .decoder
            .get_checksum_from_data()
            .is_some_and(|expected| Some(expected) != decoder.decoder.get_calculated_checksum())
        {
            return Err(archive_error("zst checksum mismatch"));
        }
        size = size
            .checked_add(count)
            .ok_or_else(|| archive_error("zst size overflow"))?;
        saw_frame = true;
    }
    if !saw_frame {
        return Err(archive_error("empty zst stream"));
    }
    Ok(size)
}

struct Inputs<'a> {
    paths: &'a [PathBuf],
    names: HashSet<String>,
    skipped: Vec<Skipped>,
    ctx: &'a mut dyn Ctx<Response>,
}

impl Inputs<'_> {
    fn each(
        &mut self,
        mut write: impl FnMut(&str, u64, Tracked<'_, File>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        for path in self.paths {
            check_stop(self.ctx)?;
            self.ctx.progress();
            let open = || -> Result<_, Error> {
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or(Error::InvalidInput("input needs a UTF-8 file name"))?;
                safe_path(name)?;
                let file = open_file(path)?;
                let size = file.metadata()?.len();
                Ok((name, file, size))
            };
            match open() {
                Ok((name, file, size)) if self.names.insert(name.to_owned()) => {
                    let result = write(
                        name,
                        size,
                        Tracked {
                            reader: file,
                            ctx: self.ctx,
                        },
                    );
                    stopped(result, self.ctx)?;
                }
                Ok(_) => self
                    .skipped
                    .push(skip(path, "duplicate file name", self.ctx)),
                Err(error) => self.skipped.push(skip(path, error, self.ctx)),
            }
        }
        if self.names.is_empty() {
            return Err(Error::InvalidInput("no readable input files"));
        }
        Ok(())
    }
}

pub(super) fn pack(
    format: Format,
    files: &[PathBuf],
    output: &mut File,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Vec<Skipped>, Error> {
    if files.is_empty() {
        return Err(Error::InvalidInput("pack requires at least one file"));
    }
    if format == Format::Zst && files.len() != 1 {
        return Err(Error::InvalidInput("zst takes exactly one file"));
    }
    let mut inputs = Inputs {
        paths: files,
        names: HashSet::new(),
        skipped: Vec::new(),
        ctx,
    };
    match format {
        Format::Zip => {
            let mut archive = zip::ZipWriter::new(output);
            inputs.each(|name, size, mut reader| {
                let options = SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated)
                    .large_file(size >= u64::from(u32::MAX));
                archive.start_file(name, options).map_err(archive_error)?;
                io::copy(&mut reader, &mut archive)?;
                Ok(())
            })?;
            archive.finish().map_err(archive_error)?;
        }
        Format::Tar => pack_tar(output, &mut inputs)?,
        Format::TarGz => {
            let mut encoder = GzEncoder::new(output, Compression::default());
            pack_tar(&mut encoder, &mut inputs)?;
            encoder.finish()?;
        }
        Format::SevenZip => {
            let mut archive = ArchiveWriter::new(output).map_err(archive_error)?;
            inputs.each(|name, size, reader| {
                let mut entry = ArchiveEntry::new_file(name);
                if size == 0 {
                    entry.has_stream = false;
                }
                archive
                    .push_archive_entry(entry, (size != 0).then_some(reader))
                    .map_err(archive_error)?;
                Ok(())
            })?;
            archive.finish()?;
        }
        Format::Zst => inputs.each(|_, _, mut reader| {
            // The encoder API assumes infallible I/O. Feed it small slices and
            // write each compressed frame separately so I/O errors can be returned.
            let mut chunk = [0; 64 * 1024];
            let mut first = true;
            loop {
                let len = reader.read(&mut chunk)?;
                if len == 0 && !first {
                    break;
                }
                let compressed =
                    encoding::compress_to_vec(&chunk[..len], encoding::CompressionLevel::Fastest);
                output.write_all(&compressed)?;
                first = false;
                if len == 0 {
                    break;
                }
            }
            Ok(())
        })?,
    }
    Ok(inputs.skipped)
}

fn pack_tar(output: impl Write, inputs: &mut Inputs<'_>) -> Result<(), Error> {
    let mut archive = tar::Builder::new(output);
    inputs.each(|name, size, reader| {
        let mut header = tar::Header::new_gnu();
        header.set_size(size);
        header.set_mode(0o644);
        let mut reader = reader.take(size);
        archive.append_data(&mut header, name, &mut reader)?;
        if reader.limit() != 0 {
            return Err(archive_error("input became shorter while packing"));
        }
        Ok(())
    })?;
    archive.finish()?;
    Ok(())
}
