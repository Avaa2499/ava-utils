use super::{Ctx, Error, Line, Response};

const HEADER: &str =
    "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext";

pub(super) fn parse(bytes: &[u8], ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let rows = bytes.split(|&byte| byte == b'\n');
    let mut lines = Vec::new();
    let mut current: Option<([u64; 4], Line)> = None;
    for (index, raw) in rows.enumerate() {
        if ctx.stopping() {
            return Err(Error::Stopped);
        }
        let bad = || Error::InvalidOutput { row: index + 1 };
        let row = std::str::from_utf8(raw).map_err(|_| bad())?;
        let row = row.strip_suffix('\r').unwrap_or(row);
        if index == 0 {
            if row != HEADER {
                return Err(bad());
            }
            continue;
        }
        if row.is_empty() {
            continue;
        }
        let fields: Vec<_> = row.splitn(12, '\t').collect();
        let [
            level,
            page,
            block,
            paragraph,
            line,
            _,
            left,
            top,
            width,
            height,
            _,
            word,
        ] = fields.as_slice()
        else {
            return Err(bad());
        };
        match *level {
            "1" | "2" | "3" | "4" => {
                if let Some((_, line)) = current.take() {
                    finish(line, &mut lines, ctx);
                }
            }
            "5" => {}
            _ => return Err(bad()),
        }
        if matches!(*level, "4" | "5") {
            let number = |field: &str| field.parse::<u64>().map_err(|_| bad());
            let key = [
                number(page)?,
                number(block)?,
                number(paragraph)?,
                number(line)?,
            ];
            if *level == "4" {
                current = Some((
                    key,
                    Line {
                        text: String::new(),
                        page: key[0].checked_sub(1).ok_or_else(bad)?,
                        left: number(left)?,
                        top: number(top)?,
                        width: number(width)?,
                        height: number(height)?,
                    },
                ));
            } else {
                let (parent, line) = current.as_mut().ok_or_else(bad)?;
                if *parent != key {
                    return Err(bad());
                }
                if !word.is_empty() {
                    if !line.text.is_empty() {
                        line.text.push(' ');
                    }
                    line.text.push_str(word);
                }
            }
        }
    }
    if let Some((_, line)) = current {
        finish(line, &mut lines, ctx);
    }
    let text = lines
        .iter()
        .map(|line| line.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Response { text, lines })
}

fn finish(line: Line, lines: &mut Vec<Line>, ctx: &mut dyn Ctx<Response>) {
    if !line.text.is_empty() {
        lines.push(line);
    }
    ctx.progress();
}
