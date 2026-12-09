//! The wrap pass's table branch: a table source line arrives already laid
//! out to the available width, so it is never re-wrapped — it is projected
//! straight into one segment per visual row.
//!
//! Kept out of the wrap pass's own module to keep that module under its
//! size budget, and because "a pre-laid-out line bypasses greedy
//! breaking entirely" is a distinct concern from the greedy breaker itself.

use super::decor::{SegmentPosition, attach};
use super::query::span_visible_len;
use super::{ColumnIndex, WrapSegment};
use crate::syntax::{RowBoundary, SyntaxLine, SyntaxSpan, TableRole, TableRowInfo};

/// A table `WrapSegment`'s own geometry — the `WrapSegment`-level
/// projection of `SyntaxLine`'s `TableRowInfo` (`col_widths`/`role` carried
/// unchanged; `boundary` too, since Grid never splits one source line into
/// more than one row-1 segment — Wrapped/Pivoted layout is what makes a
/// single source line's `extra_rows` produce more than one segment). The
/// display pass reads this to decide where to synthesize a top/bottom/
/// inter-row border row.
#[derive(Clone, Debug)]
pub struct TableSegInfo {
    pub col_widths: Vec<usize>,
    pub role: TableRole,
    pub boundary: RowBoundary,
    /// Carried through from the source line: a Pivoted table draws no box,
    /// so no border rows may be synthesised around it.
    pub boxed: bool,
    /// Display cells of container indent (a list item's continuation
    /// indent) in front of every row of this table. Row 1 carries it as
    /// source text; continuation rows and synthesised borders have no source
    /// and read it from here, so the whole table stays in one column.
    pub indent: usize,
}

/// A table source line's row 1 is `line.spans` (already tiled by the table
/// renderer) and never re-wrapped — Grid layout leaves `extra_rows` empty,
/// so this pushes exactly one segment; Wrapped/Pivoted push one more per
/// `extra_rows` entry. Row 1 tiles the source line, so it owns every syntax
/// column of the line; the extra rows are laid out from rendered text that
/// no source column maps into, so each owns an empty extent at the line's
/// end.
///
/// `info.boundary` describes the LOGICAL row's own boundary (whether a top
/// and/or bottom border belongs around it) — a property of the source line
/// as a whole, not of any one of its visual sub-rows. Only the FIRST
/// segment may ever carry a `First`/`Only` boundary (the top border goes
/// before it) and only the LAST segment may ever carry a `Last`/`Only`
/// boundary (the bottom border goes after it): every segment in between —
/// and, for a Grid line, there is exactly one segment so this never fires —
/// is forced to `Middle`, so `DisplaySnapshot::expand_tables` never
/// synthesises a border between two visual rows of the SAME wrapped line.
pub(super) fn wrap_table_line(
    line_idx: usize,
    line: &SyntaxLine,
    info: &TableRowInfo,
    width: usize,
    segments: &mut Vec<WrapSegment>,
) {
    let source_len: usize = line.spans.iter().map(|span| span.range().len()).sum();
    let total_segments = 1 + info.extra_rows.len();
    let starts = matches!(info.boundary, RowBoundary::First | RowBoundary::Only);
    let ends = matches!(info.boundary, RowBoundary::Last | RowBoundary::Only);
    let seg_boundary = |i: usize| -> RowBoundary {
        let is_first = i == 0;
        let is_last = i == total_segments - 1;
        match (starts && is_first, ends && is_last) {
            (true, true) => RowBoundary::Only,
            (true, false) => RowBoundary::First,
            (false, true) => RowBoundary::Last,
            (false, false) => RowBoundary::Middle,
        }
    };

    segments.push(WrapSegment {
        spans: line.spans.clone(),
        model_line: line_idx,
        source: 0..source_len,
        table: Some(TableSegInfo {
            col_widths: info.col_widths.clone(),
            role: info.role,
            boundary: seg_boundary(0),
            boxed: info.boxed,
            indent: info.indent,
        }),
        decor: attach(line.decor.as_ref(), SegmentPosition::First, width),
        columns: std::sync::OnceLock::from(ColumnIndex::default()),
    });
    for (k, extra) in info.extra_rows.iter().enumerate() {
        segments.push(WrapSegment {
            spans: extra.clone(),
            model_line: line_idx,
            source: source_len..source_len,
            table: Some(TableSegInfo {
                col_widths: info.col_widths.clone(),
                role: info.role,
                boundary: seg_boundary(k + 1),
                boxed: info.boxed,
                indent: info.indent,
            }),
            decor: attach(line.decor.as_ref(), SegmentPosition::Continuation, width),
            columns: std::sync::OnceLock::from(ColumnIndex::default()),
        });
    }
}

// Where each syntax column of a rendered table line shows in its first row's
// text, as a byte column, in one forward pass: `cols` must ascend and the
// answers come back in the same order. The row's spans tile the source line
// in order, so a span's source extent is its `range` length; inside a
// substituted span a column shows at the first char whose provenance is at
// or after that source byte, which skips borders and padding.
pub(super) fn visible_cols(spans: &[SyntaxSpan], cols: &[usize]) -> Vec<usize> {
    let mut visible_cols = Vec::with_capacity(cols.len());
    let mut pending = cols.iter().copied().peekable();
    let mut source = 0usize;
    let mut visible = 0usize;
    for span in spans {
        let source_len = span.range().len();
        let locals: Vec<usize> = std::iter::from_fn(|| {
            pending
                .next_if(|&col| col < source + source_len)
                .map(|col| col - source)
        })
        .collect();
        let in_span = match span {
            SyntaxSpan::Identical { .. } => locals,
            SyntaxSpan::Substituted {
                text,
                range,
                cell_map,
                ..
            } => substituted_visible_cols(text, range.start, cell_map, &locals),
        };
        visible_cols.extend(in_span.into_iter().map(|local| visible + local));
        source += source_len;
        visible += span_visible_len(span);
    }
    visible_cols.resize(cols.len(), visible);
    visible_cols
}

fn substituted_visible_cols(
    text: &str,
    source_start: usize,
    cell_map: &[Option<u32>],
    locals: &[usize],
) -> Vec<usize> {
    let mut head = text.char_indices().zip(cell_map).peekable();
    locals
        .iter()
        .map(|&local| {
            let target = source_start + local;
            while head
                .next_if(|(_, mapped)| !mapped.is_some_and(|m| m as usize >= target))
                .is_some()
            {}
            head.peek().map_or(text.len(), |&((at, _), _)| at)
        })
        .collect()
}

pub(super) fn source_cols(spans: &[SyntaxSpan], bytes: &[usize]) -> Vec<usize> {
    let mut cols = Vec::with_capacity(bytes.len());
    let mut pending = bytes.iter().copied().peekable();
    let mut source = 0usize;
    let mut visible = 0usize;
    for span in spans {
        let source_len = span.range().len();
        let visible_len = span_visible_len(span);
        let locals: Vec<usize> = std::iter::from_fn(|| {
            pending
                .next_if(|&byte| byte < visible + visible_len)
                .map(|byte| byte - visible)
        })
        .collect();
        let in_span = match span {
            SyntaxSpan::Identical { .. } => locals,
            SyntaxSpan::Substituted {
                text,
                range,
                cell_map,
                ..
            } => substituted_source_cols(text, range.len(), range.start, cell_map, &locals),
        };
        cols.extend(
            in_span
                .into_iter()
                .map(|local| source + local.min(source_len)),
        );
        source += source_len;
        visible += visible_len;
    }
    cols.resize(bytes.len(), source);
    cols
}

pub(super) fn source_col(spans: &[SyntaxSpan], col: usize) -> usize {
    source_cols(spans, &[col]).first().copied().unwrap_or(0)
}

// Each ascending local byte column resolves to the first char with provenance
// at or after the char it falls in. The scan for that char is cached while
// later columns still precede it, so a span of any length is walked once.
fn substituted_source_cols(
    text: &str,
    source_len: usize,
    source_start: usize,
    cell_map: &[Option<u32>],
    locals: &[usize],
) -> Vec<usize> {
    let mut head = text.char_indices().zip(cell_map).enumerate().peekable();
    let mut next_mapped: Option<(usize, Option<u32>)> = None;
    locals
        .iter()
        .map(|&local| {
            while head
                .next_if(|(_, ((at, ch), _))| at + ch.len_utf8() <= local)
                .is_some()
            {}
            let head_at = head.peek().map(|&(at, _)| at);
            let mapped = head_at.and_then(|at| match next_mapped {
                Some((until, mapped)) if at <= until => mapped,
                _ => {
                    let found = head
                        .clone()
                        .find_map(|(i, (_, mapped))| mapped.map(|m| (i, m)));
                    next_mapped = Some(found.map_or((usize::MAX, None), |(i, m)| (i, Some(m))));
                    found.map(|(_, m)| m)
                }
            });
            mapped.map_or(source_len, |m| (m as usize).saturating_sub(source_start))
        })
        .collect()
}
