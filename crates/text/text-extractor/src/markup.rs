use super::{Error, Response, step};
use au_core::Ctx;
use ego_tree::iter::Edge;
use pulldown_cmark::{Options, Parser};
use scraper::{Html, Node};

pub(super) fn markdown(source: &str, ctx: &mut dyn Ctx<Response>) -> Result<String, Error> {
    let mut rendered = String::new();
    let mut status = Ok(());
    let events = Parser::new_ext(
        source,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH,
    )
    .take_while(|_| {
        status = step(ctx);
        status.is_ok()
    });
    pulldown_cmark::html::push_html(&mut rendered, events);
    status?;
    html(&rendered, ctx)
}

pub(super) fn html(source: &str, ctx: &mut dyn Ctx<Response>) -> Result<String, Error> {
    let doc = Html::parse_document(source);
    let mut text = String::new();
    let mut hidden = None;
    let mut preformatted = false;
    let mut cells = 0usize;
    for edge in doc.root_element().traverse() {
        step(ctx)?;
        let node = match edge {
            Edge::Open(node) | Edge::Close(node) => node,
        };
        if let Some(id) = hidden {
            if matches!(edge, Edge::Close(_)) && node.id() == id {
                hidden = None;
            }
            continue;
        }
        match (edge, node.value()) {
            (Edge::Open(_), Node::Element(element)) => {
                let name = element.name();
                if matches!(name, "head" | "script" | "style" | "template" | "noscript")
                    || element.attr("hidden").is_some()
                {
                    hidden = Some(node.id());
                } else if matches!(name, "td" | "th") {
                    cells += 1;
                } else if name == "br" {
                    separate(&mut text, 1, cells);
                } else if name == "pre" {
                    separate(&mut text, 2, cells);
                    preformatted = true;
                } else if block(name) {
                    separate(&mut text, 2, cells);
                } else if name == "img"
                    && let Some(alt) = element.attr("alt")
                {
                    append_collapsed(&mut text, alt);
                }
            }
            (Edge::Close(_), Node::Element(element)) => match element.name() {
                "pre" => {
                    preformatted = false;
                    separate(&mut text, 2, cells);
                }
                "td" | "th" => {
                    cells -= 1;
                    trim_end(&mut text, [' ', '\n']);
                    text.push('\t');
                }
                "tr" => {
                    if text.ends_with('\t') {
                        text.pop();
                    }
                    line_break(&mut text, 1);
                }
                "li" => separate(&mut text, 1, cells),
                name if block(name) => separate(&mut text, 2, cells),
                _ => {}
            },
            (Edge::Open(_), Node::Text(value)) if preformatted => text.push_str(value),
            (Edge::Open(_), Node::Text(value)) => append_collapsed(&mut text, value),
            _ => {}
        }
    }
    Ok(text)
}

fn block(name: &str) -> bool {
    matches!(
        name,
        "p" | "div"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "main"
            | "aside"
            | "blockquote"
            | "ul"
            | "ol"
            | "dl"
            | "dt"
            | "dd"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "table"
            | "caption"
            | "hr"
    )
}

fn append_collapsed(text: &mut String, value: &str) {
    for ch in value.chars() {
        if ch.is_whitespace() {
            if text.ends_with(|previous: char| !previous.is_whitespace()) {
                text.push(' ');
            }
        } else {
            text.push(ch);
        }
    }
}

fn separate(text: &mut String, lines: usize, cells: usize) {
    if cells == 0 {
        line_break(text, lines);
    } else {
        append_collapsed(text, " ");
    }
}

pub(super) fn line_break(text: &mut String, count: usize) {
    trim_end(text, [' ']);
    if !text.is_empty() {
        let existing = text.bytes().rev().take_while(|&byte| byte == b'\n').count();
        text.extend(std::iter::repeat_n('\n', count.saturating_sub(existing)));
    }
}

pub(super) fn trim_end<const N: usize>(text: &mut String, chars: [char; N]) {
    text.truncate(text.trim_end_matches(chars).len());
}
