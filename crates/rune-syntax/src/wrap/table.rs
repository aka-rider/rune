//! The wrap pass's table branch: a table source line arrives already laid
//! out to the available width, so it is never re-wrapped — it is projected
//! straight into one segment per visual row.
//!
//! Kept out of the wrap pass's own module to keep that module under its
//! size budget, and because "a pre-laid-out line bypasses greedy
//! breaking entirely" is a distinct concern from the greedy breaker itself.

use super::WrapSegment;
use super::query::span_visible_len;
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
        // A table source line is never decorated (WP2.S5: "Table lines:
        // never decorated") — its own row geometry is described by `table`.
        decor: None,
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
            decor: None,
        });
    }
}

/// Where syntax column `col` of a rendered table line shows in its first
/// row's text, as a byte column. The row's spans tile the source line in
/// order, so a span's source extent is its `range` length; inside a
/// substituted span the column shows at the first char whose provenance is
/// at or after that source byte, which skips borders and padding.
pub(super) fn visible_col(spans: &[SyntaxSpan], col: usize) -> usize {
    let mut source = 0usize;
    let mut visible = 0usize;
    for span in spans {
        let source_len = span.range().len();
        if col < source + source_len {
            return visible + visible_col_in_span(span, col - source);
        }
        source += source_len;
        visible += span_visible_len(span);
    }
    visible
}

fn visible_col_in_span(span: &SyntaxSpan, local: usize) -> usize {
    match span {
        SyntaxSpan::Identical { .. } => local,
        SyntaxSpan::Substituted {
            text,
            range,
            cell_map,
            ..
        } => {
            let target = range.start + local;
            text.char_indices()
                .zip(cell_map)
                .find(|(_, mapped)| mapped.is_some_and(|m| m as usize >= target))
                .map_or(text.len(), |((at, _), _)| at)
        }
    }
}

/// The inverse of `visible_col`: the syntax column a byte column of a
/// rendered table line's first row stands for. A decorative char stands for
/// the next char with provenance, or for the end of its span.
pub(super) fn source_col(spans: &[SyntaxSpan], col: usize) -> usize {
    let mut source = 0usize;
    let mut visible = 0usize;
    for span in spans {
        let source_len = span.range().len();
        let visible_len = span_visible_len(span);
        if col < visible + visible_len {
            return source + source_col_in_span(span, col - visible).min(source_len);
        }
        source += source_len;
        visible += visible_len;
    }
    source
}

fn source_col_in_span(span: &SyntaxSpan, local: usize) -> usize {
    match span {
        SyntaxSpan::Identical { .. } => local,
        SyntaxSpan::Substituted {
            text,
            range,
            cell_map,
            ..
        } => text
            .char_indices()
            .zip(cell_map)
            .skip_while(|((at, ch), _)| at + ch.len_utf8() <= local)
            .find_map(|(_, mapped)| *mapped)
            .map_or(range.len(), |m| (m as usize).saturating_sub(range.start)),
    }
}
