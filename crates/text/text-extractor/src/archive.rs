use super::markup::{html, line_break, trim_end};
use super::{Error, OUTPUT_LIMIT, Response, decode, invalid, read_bytes, step};
use au_core::{Ctx, Level};
use percent_encoding::percent_decode_str;
use quick_xml::NsReader;
use quick_xml::escape::unescape;
use quick_xml::events::Event;
use quick_xml::name::ResolveResult;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use zip::ZipArchive;

const WORD_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const STRICT_WORD_NS: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";
const OFFICE_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const TEXT_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
const TABLE_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";

fn member(
    archive: &mut ZipArchive<File>,
    name: &str,
    ctx: &mut dyn Ctx<Response>,
) -> Result<String, Error> {
    step(ctx)?;
    let file = archive
        .by_name(name)
        .map_err(|error| invalid(format!("{name}: {error}")))?;
    let bytes = read_bytes(file.take(OUTPUT_LIMIT + 1), ctx)?;
    if bytes.len() as u64 > OUTPUT_LIMIT {
        return Err(invalid(format!("{name}: member exceeds 64 MiB")));
    }
    decode(bytes)
}

pub(super) fn office(
    file: File,
    suffix: &str,
    ctx: &mut dyn Ctx<Response>,
) -> Result<String, Error> {
    let word = suffix == "docx";
    let name = if word {
        "word/document.xml"
    } else {
        "content.xml"
    };
    let mut archive = ZipArchive::new(file).map_err(invalid)?;
    let xml = member(&mut archive, name, ctx)?;
    let mut reader = NsReader::from_str(&xml);
    reader.config_mut().expand_empty_elements = true;
    let mut text = String::new();
    let mut depth = 0usize;
    let mut body = None;
    let mut found_body = false;
    let mut literal = None;
    let mut skipped = None;
    let mut cells = 0usize;
    loop {
        step(ctx)?;
        let (namespace, event) = reader.read_resolved_event().map_err(invalid)?;
        let namespace = match namespace {
            ResolveResult::Bound(ns) => ns.0,
            _ => "",
        };
        let word_element = word && matches!(namespace, WORD_NS | STRICT_WORD_NS);
        match event {
            Event::Start(tag) => {
                depth += 1;
                let local = tag.local_name();
                let local = local.as_ref();
                if body.is_none() {
                    if (word_element && local == "body")
                        || (!word && namespace == OFFICE_NS && local == "text")
                    {
                        body = Some(depth);
                        found_body = true;
                    }
                    continue;
                }
                if skipped.is_some() {
                    continue;
                }
                match (namespace, word_element, local) {
                    (_, true, "del" | "moveFrom")
                    | (OFFICE_NS, false, "annotation")
                    | (TEXT_NS, false, "tracked-changes") => skipped = Some(depth),
                    (_, true, "t") | (TEXT_NS, false, "p" | "h") => literal = Some(depth),
                    (_, true, "tab") | (TEXT_NS, false, "tab") => text.push('\t'),
                    (_, true, "br" | "cr") | (TEXT_NS, false, "line-break") => {
                        line_break(&mut text, 1)
                    }
                    (_, true, "tc") | (TABLE_NS, false, "table-cell" | "covered-table-cell") => {
                        cells += 1
                    }
                    (TEXT_NS, false, "s") => {
                        let mut count = 1;
                        for attr in tag.attributes() {
                            let attr = attr.map_err(invalid)?;
                            if attr.key.local_name().as_ref() == "c" {
                                count = attr
                                    .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                    .map_err(invalid)?
                                    .parse::<usize>()
                                    .map_err(invalid)?;
                            }
                        }
                        if count > 64 * 1024 {
                            return Err(invalid("OpenDocument space count exceeds 65536"));
                        }
                        text.extend(std::iter::repeat_n(' ', count));
                    }
                    _ => {}
                }
            }
            Event::End(tag) => {
                if skipped == Some(depth) {
                    skipped = None;
                } else if skipped.is_none() && body.is_some() {
                    let local = tag.local_name();
                    match (namespace, word_element, local.as_ref()) {
                        (_, true, "p") | (TEXT_NS, false, "p" | "h") if cells > 0 => {
                            if text.ends_with(|ch: char| !ch.is_whitespace()) {
                                text.push(' ');
                            }
                        }
                        (_, true, "p" | "tbl")
                        | (TEXT_NS, false, "p" | "h")
                        | (TABLE_NS, false, "table") => line_break(&mut text, 2),
                        (_, true, "tc")
                        | (TABLE_NS, false, "table-cell" | "covered-table-cell") => {
                            cells = cells.saturating_sub(1);
                            trim_end(&mut text, [' ']);
                            text.push('\t');
                        }
                        (_, true, "tr") | (TABLE_NS, false, "table-row") => {
                            if text.ends_with('\t') {
                                text.pop();
                            }
                            line_break(&mut text, 1);
                        }
                        _ => {}
                    }
                }
                if literal == Some(depth) {
                    literal = None;
                }
                if body == Some(depth) {
                    body = None;
                }
                depth = depth.saturating_sub(1);
            }
            Event::Text(value) if skipped.is_none() && literal.is_some() => {
                text.push_str(&value);
            }
            Event::CData(value) if skipped.is_none() && literal.is_some() => {
                text.push_str(value.as_ref());
            }
            Event::GeneralRef(value) if skipped.is_none() && literal.is_some() => {
                let entity = format!("&{};", value.as_ref());
                text.push_str(&unescape(&entity).map_err(invalid)?);
            }
            Event::Eof if depth == 0 && found_body => return Ok(text),
            Event::Eof => {
                return Err(invalid(format!(
                    "{name}: missing or unclosed document body"
                )));
            }
            _ => {}
        }
    }
}

#[derive(Deserialize)]
struct Container {
    rootfiles: RootFiles,
}

#[derive(Deserialize)]
struct RootFiles {
    rootfile: Vec<RootFile>,
}

#[derive(Deserialize)]
struct RootFile {
    #[serde(rename = "@full-path")]
    path: String,
}

#[derive(Deserialize)]
struct Package {
    manifest: Manifest,
    spine: Spine,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    item: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    #[serde(rename = "@id")]
    id: String,
    #[serde(rename = "@href")]
    href: String,
}

#[derive(Deserialize)]
struct Spine {
    #[serde(default)]
    itemref: Vec<ItemRef>,
}

#[derive(Deserialize)]
struct ItemRef {
    #[serde(rename = "@idref")]
    id: String,
}

pub(super) fn epub(
    file: File,
    warnings: &mut Vec<String>,
    ctx: &mut dyn Ctx<Response>,
) -> Result<String, Error> {
    let mut archive = ZipArchive::new(file).map_err(invalid)?;
    let xml = member(&mut archive, "META-INF/container.xml", ctx)?;
    let container: Container = quick_xml::de::from_str(&xml).map_err(invalid)?;
    let package = container
        .rootfiles
        .rootfile
        .first()
        .ok_or_else(|| invalid("EPUB has no package document"))?;
    let path = &package.path;
    let xml = member(&mut archive, path, ctx)?;
    let package: Package = quick_xml::de::from_str(&xml).map_err(invalid)?;
    let items: HashMap<_, _> = package
        .manifest
        .item
        .into_iter()
        .map(|item| (item.id, item.href))
        .collect();

    let mut text = String::new();
    for chapter in package.spine.itemref {
        step(ctx)?;
        let result = (|| {
            let href = items
                .get(&chapter.id)
                .ok_or_else(|| invalid("missing manifest item"))?;
            let name = chapter_path(path, href)?;
            let content = member(&mut archive, &name, ctx)?;
            html(&content, ctx)
        })();
        match result {
            Ok(chapter) if !chapter.trim().is_empty() => {
                line_break(&mut text, 2);
                text.push_str(chapter.trim());
                if text.len() as u64 > OUTPUT_LIMIT {
                    return Err(invalid("text exceeds 64 MiB"));
                }
            }
            Ok(_) => {}
            Err(Error::Stopped) => return Err(Error::Stopped),
            Err(error) => {
                let warning = format!("Skipped EPUB item {:?}: {error}", chapter.id);
                ctx.log(Level::Yellow, &warning);
                warnings.push(warning);
            }
        }
    }
    Ok(text)
}

fn chapter_path(package: &str, href: &str) -> Result<String, Error> {
    let href = href.split(['#', '?']).next().unwrap_or_default();
    if href.is_empty()
        || href.starts_with('/')
        || href
            .split('/')
            .next()
            .is_some_and(|part| part.contains(':'))
    {
        return Err(invalid("expected a local EPUB chapter path"));
    }
    let mut parts: Vec<_> = package
        .rsplit_once('/')
        .map_or("", |(folder, _)| folder)
        .split('/')
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect();
    for part in href.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.pop().is_some() => {}
            ".." => return Err(invalid("EPUB chapter path leaves the archive")),
            part => {
                let decoded = percent_decode_str(part).decode_utf8().map_err(invalid)?;
                if decoded.contains(['/', '\\', '\0']) || matches!(decoded.as_ref(), "." | "..") {
                    return Err(invalid("invalid EPUB chapter path component"));
                }
                parts.push(decoded.into_owned());
            }
        }
    }
    Ok(parts.join("/"))
}
