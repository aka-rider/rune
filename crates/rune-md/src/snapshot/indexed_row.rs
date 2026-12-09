use rune_core::buffer::Buffer;
use rune_core::coords::{BufferOffset, BufferPoint, SyntaxPoint, VisualCol};
use rune_syntax::SyntaxSpan;
use rune_syntax::wrap::WrapSegment;

use crate::element::doc::ViewSnapshotsInner;

#[derive(Clone, Copy, Debug)]
pub(super) struct Stop {
    pub(super) col: usize,
    pub(super) offset: usize,
}

// A line drawn on one long row whose visible text is a verbatim run of the
// buffer: every cluster boundary is a caret stop at its own offset, so a pick
// seeks the column through the row's column index instead of listing every
// stop of the line.
#[derive(Debug)]
pub(super) struct IndexedRow<'a> {
    pub(super) wrap_row: usize,
    segment: &'a WrapSegment,
    buf: &'a Buffer,
    line: usize,
    first_col: usize,
    line_end: Option<Stop>,
}

impl<'a> IndexedRow<'a> {
    pub(super) fn new(
        view: &'a ViewSnapshotsInner,
        buf: &'a Buffer,
        line: usize,
        line_end: impl FnOnce(&WrapSegment, usize) -> Option<Stop>,
    ) -> Option<IndexedRow<'a>> {
        let wrap = &view.wrap;
        let wrap_row = wrap.model_line_to_first_row(line);
        let segment = wrap.segments().get(wrap_row)?;
        let alone = segment.model_line == line
            && wrap
                .segments()
                .get(wrap_row + 1)
                .is_none_or(|next| next.model_line != line);
        if !alone || segment.table.is_some() || segment.columns().is_empty() {
            return None;
        }
        let range = verbatim_range(&segment.spans)?;
        let line_start = buf.caret_offset(BufferPoint { line, col: 0 });
        let buffer_offset =
            |col: usize| line_start + view.syntax.syntax_to_buffer(SyntaxPoint { line, col }).col;
        let verbatim = buffer_offset(segment.source.start) == range.start
            && buffer_offset(segment.source.end) == range.end;
        if !verbatim {
            return None;
        }
        Some(IndexedRow {
            wrap_row,
            segment,
            buf,
            line,
            first_col: range.start - line_start,
            line_end: line_end(segment, wrap_row),
        })
    }

    pub(super) fn pick(&self, desired: VisualCol) -> BufferOffset {
        let at = self
            .segment
            .columns()
            .first_boundary_of_widest_column_within(
                self.buf.content(),
                &self.segment.spans,
                desired.0,
            );
        match self.line_end {
            Some(end) if end.col <= desired.0 && end.col >= at.cells => BufferOffset(end.offset),
            _ => BufferOffset(self.buf.caret_offset(BufferPoint {
                line: self.line,
                col: self.first_col + at.byte,
            })),
        }
    }
}

fn verbatim_range(spans: &[SyntaxSpan]) -> Option<std::ops::Range<usize>> {
    let mut range: Option<std::ops::Range<usize>> = None;
    for span in spans {
        let SyntaxSpan::Identical { .. } = span else {
            return None;
        };
        let next = span.range();
        range = match range {
            None => Some(next),
            Some(so_far) if so_far.end == next.start => Some(so_far.start..next.end),
            Some(_) => return None,
        };
    }
    range
}
