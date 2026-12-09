//! `WRAP-RT` — the syntax↔wrap coordinate maps agree with each other over
//! every caret-reachable syntax column of every line: `line in
//! 0..line_lens.len()`, `col` a grapheme-cluster boundary in
//! `0..=line_lens[line]` (both functions clamp outside it, and a caret never
//! lands mid-cluster). A prose line's round trip
//! `wrap_to_syntax(syntax_to_wrap(p))` is an identity. A rendered table
//! line draws only some source columns (pipes and padding are not drawn),
//! so its round trip snaps an undrawn column to a drawn one: there it must
//! stay on the line and be idempotent. `wrap_rt` always probes
//! `line_lens[line]` itself, so a deliberately too-large bound still trips a
//! violation.

use std::ops::Range;

use rune_core::coords::SyntaxPoint;
use rune_syntax::wrap::{WrapSegment, WrapSnapshot};
use unicode_segmentation::UnicodeSegmentation;

use super::Violation;

/// The exact in-domain upper bound per line: the end of the syntax columns
/// its wrap segments own. Caller-supplied to `wrap_rt` (not baked into it)
/// so a test can hand it a deliberately wrong bound without constructing a
/// broken `WrapSnapshot`.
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

/// `line`'s syntax-space text, and whether it is a rendered table line: a
/// prose line's segments concatenate its visible text; a rendered table
/// line's first segment tiles its source.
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

/// `WRAP-RT` (L0, sampled per G19) — see module docs for the domain.
///
/// Active-document-switch-safe: takes a single already-synced `WrapSnapshot`
/// and `content`, both read off whichever document is active at that ONE
/// point in time.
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
