use std::ops::Range;

use rune_core::coords::SyntaxPoint;
use rune_syntax::wrap::{WrapSegment, WrapSnapshot};
use unicode_segmentation::UnicodeSegmentation;

use super::Violation;

pub fn wrap_line_lens(wrap: &WrapSnapshot, line_count: usize) -> Vec<usize> {
    (0..line_count)
        .map(|line| {
            line_segments(wrap, line)
                .map(|seg| seg.source.end)
                .max()
                .unwrap_or(0)
        })
        .collect()
}

fn line_segments(wrap: &WrapSnapshot, line: usize) -> impl Iterator<Item = &WrapSegment> {
    wrap.segments()
        .iter()
        .skip(wrap.model_line_to_first_row(line))
        .take_while(move |seg| seg.model_line == line)
}

fn line_text(
    content: &str,
    wrap: &WrapSnapshot,
    line: usize,
) -> Result<(String, bool), Range<usize>> {
    let mut segments = line_segments(wrap, line).peekable();
    let table = segments.peek().is_some_and(|seg| seg.table.is_some());
    let text = if table {
        segments
            .next()
            .into_iter()
            .flat_map(|seg| &seg.spans)
            .map(|sp| content.get(sp.range()).ok_or_else(|| sp.range()))
            .collect::<Result<String, _>>()?
    } else {
        segments
            .flat_map(|seg| &seg.spans)
            .map(|sp| sp.text(content))
            .collect()
    };
    Ok((text, table))
}

pub fn wrap_rt(content: &str, wrap: &WrapSnapshot, line_lens: &[usize]) -> Option<Violation> {
    let round_trip = |sp: SyntaxPoint| wrap.wrap_to_syntax(content, wrap.syntax_to_wrap(sp));
    for (line, &len) in line_lens.iter().enumerate() {
        let (text, table) = match line_text(content, wrap, line) {
            Ok(found) => found,
            Err(range) => {
                return Some(Violation::new(
                    "WRAP-RT",
                    format!("line {line} has a table span {range:?} outside the content"),
                ));
            }
        };
        let mut cols: Vec<usize> = text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .filter(|&c| c <= len)
            .collect();
        if !cols.contains(&len) {
            cols.push(len);
        }
        for col in cols {
            let sp = SyntaxPoint { line, col };
            let sp2 = round_trip(sp);
            let holds = if table {
                sp2.line == line && sp2.col <= len && round_trip(sp2) == sp2
            } else {
                sp2 == sp
            };
            if !holds {
                let kind = if table { "table" } else { "prose" };
                return Some(Violation::new(
                    "WRAP-RT",
                    format!("wrap_to_syntax(syntax_to_wrap({sp:?})) = {sp2:?} on a {kind} line"),
                ));
            }
        }
    }
    None
}
