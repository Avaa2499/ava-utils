use super::{Ctx, Error, RecentFile, Response, warn};
use jiff::Timestamp;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::ResolveResult;
use quick_xml::{NsReader, XmlVersion};
use std::io::BufRead;

const DESKTOP_BOOKMARKS: &str = "http://www.freedesktop.org/standards/desktop-bookmarks";

pub(super) fn read(
    input: impl BufRead,
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
) -> Result<(), Error> {
    let mut reader = NsReader::from_reader(input);
    reader.config_mut().expand_empty_elements = true;
    let mut buffer = Vec::new();
    let mut elements = Vec::new();
    let mut root_seen = false;
    let mut bookmark = None;
    let mut files = Vec::new();

    while !ctx.stopping() {
        let (namespace, event) = reader
            .read_resolved_event_into(&mut buffer)
            .map_err(Error::Xml)?;
        match event {
            Event::Start(tag) => {
                use Element::*;
                let element = Element::from_tag(&tag, namespace);
                match (elements.as_slice(), element) {
                    ([], Xbel) if !root_seen => root_seen = true,
                    ([], _) => return Err(Error::InvalidXbel("expected one xbel root")),
                    ([Xbel], BookmarkTag) => {
                        ctx.progress();
                        match Bookmark::new(&tag) {
                            Ok(value) => bookmark = Some(value),
                            Err(reason) => {
                                warn(ctx, response, format!("Skipped bookmark: {reason}"))
                            }
                        }
                    }
                    ([Xbel, BookmarkTag, Info, Metadata, Applications], Application) => {
                        ctx.progress();
                        if let Some(bookmark) = &mut bookmark
                            && let Err(reason) = bookmark.add_app(&tag)
                        {
                            warn(
                                ctx,
                                response,
                                format!("Skipped app for {:?}: {reason}", bookmark.uri),
                            );
                        }
                    }
                    _ => {}
                }
                elements.push(element);
            }
            Event::End(_) => {
                elements.pop();
                if elements.len() == 1
                    && let Some(bookmark) = bookmark.take()
                {
                    match bookmark.finish() {
                        Ok(file) => files.push(file),
                        Err(message) => warn(ctx, response, message),
                    }
                }
            }
            Event::Eof if root_seen && elements.is_empty() => break,
            Event::Eof => return Err(Error::InvalidXbel("missing or incomplete xbel root")),
            Event::Text(text)
                if elements.is_empty() && !text.bytes().all(|byte| byte.is_ascii_whitespace()) =>
            {
                return Err(Error::InvalidXbel("text outside xbel root"));
            }
            Event::CData(_) | Event::GeneralRef(_) if elements.is_empty() => {
                return Err(Error::InvalidXbel("text outside xbel root"));
            }
            _ => {}
        }
        buffer.clear();
    }
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.uri.cmp(&b.1.uri)));
    response.files = files.into_iter().map(|(_, file)| file).collect();
    Ok(())
}

#[derive(Clone, Copy)]
enum Element {
    Xbel,
    BookmarkTag,
    Info,
    Metadata,
    Applications,
    Application,
    Other,
}

impl Element {
    fn from_tag(tag: &BytesStart<'_>, namespace: ResolveResult<'_>) -> Self {
        match (namespace, tag.local_name().as_ref()) {
            (ResolveResult::Unbound, "xbel") => Self::Xbel,
            (ResolveResult::Unbound, "bookmark") => Self::BookmarkTag,
            (ResolveResult::Unbound, "info") => Self::Info,
            (ResolveResult::Unbound, "metadata") => Self::Metadata,
            (ResolveResult::Bound(ns), "applications") if ns.as_ref() == DESKTOP_BOOKMARKS => {
                Self::Applications
            }
            (ResolveResult::Bound(ns), "application") if ns.as_ref() == DESKTOP_BOOKMARKS => {
                Self::Application
            }
            _ => Self::Other,
        }
    }
}

struct Bookmark {
    uri: String,
    time: Option<Timestamp>,
    latest: Option<(Timestamp, String)>,
    undated: Option<String>,
    multiple_undated: bool,
}

impl Bookmark {
    fn new(tag: &BytesStart<'_>) -> Result<Self, String> {
        let [uri, visited, modified, added] =
            attributes(tag, ["href", "visited", "modified", "added"])?;
        let uri = uri
            .filter(|uri| !uri.trim().is_empty())
            .ok_or("missing href")?;
        let time = [visited, modified, added]
            .into_iter()
            .flatten()
            .find_map(|value| value.parse().ok());
        Ok(Self {
            uri,
            time,
            latest: None,
            undated: None,
            multiple_undated: false,
        })
    }

    fn add_app(&mut self, tag: &BytesStart<'_>) -> Result<(), String> {
        let [name, modified] = attributes(tag, ["name", "modified"])?;
        let name = name
            .filter(|name| !name.trim().is_empty())
            .ok_or("missing app name")?;
        if let Some(value) = modified {
            let time = value
                .parse::<Timestamp>()
                .map_err(|_| format!("bad app timestamp {value:?}"))?;
            if self
                .latest
                .as_ref()
                .is_none_or(|(latest, _)| time >= *latest)
            {
                self.latest = Some((time, name));
            }
        } else if self.undated.replace(name).is_some() {
            self.multiple_undated = true;
        }
        Ok(())
    }

    fn finish(self) -> Result<(Timestamp, RecentFile), String> {
        let opened = self.latest.or_else(|| {
            if self.multiple_undated {
                return None;
            }
            self.time.zip(self.undated)
        });
        let (time, app) = opened
            .ok_or_else(|| format!("Skipped {:?}: no app with a usable timestamp", self.uri))?;
        Ok((
            time,
            RecentFile {
                uri: self.uri,
                opened_ms: time.as_millisecond(),
                app,
            },
        ))
    }
}

fn attributes<const N: usize>(
    tag: &BytesStart<'_>,
    names: [&str; N],
) -> Result<[Option<String>; N], String> {
    let mut values = std::array::from_fn(|_| None);
    for attr in tag.attributes() {
        let attr = attr.map_err(|error| error.to_string())?;
        if let Some(index) = names.iter().position(|name| *name == attr.key.as_ref()) {
            values[index] = Some(
                attr.normalized_value(XmlVersion::Implicit1_0)
                    .map_err(|error| error.to_string())?
                    .into_owned(),
            );
        }
    }
    Ok(values)
}
