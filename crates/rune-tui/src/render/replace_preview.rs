use std::borrow::Cow;
use std::ops::Range;

use ratatui::style::Style;
use rune_core::assert_invariant;
use rune_md::element::doc::ViewSnapshots;
use rune_syntax::SyntaxSpan;
use rune_syntax::wrap::{ColumnStop, WrapSegment};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

use crate::app::App;
use crate::document::Document;
use crate::find::matcher::Matcher;
use crate::find::state::{FieldState, FindState};

use super::hscroll::{RowWindow, windowed_segment};
use super::splices::{PreviewSplices, Splices};
use super::{Cell, push_grapheme_cells};

pub(super) struct Preview<'a> {
    state: &'a FindState,
    replace: &'a FieldState,
    matcher: &'a Matcher,
}

pub(super) fn preview<'a>(app: &'a App, doc: &Document) -> Option<Preview<'a>> {
    let state = app.find().filter(|state| state.focused())?;
    let replace = state.replace.as_ref()?;
    let matcher = state.pattern.as_ref().ok()?;
    let current = state.doc == app.active && state.buffer_version == doc.buffer().version();
    current.then_some(Preview {
        state,
        replace,
        matcher,
    })
}

impl Preview<'_> {
    pub(super) fn splices_for(
        &self,
        view: &ViewSnapshots,
        content: &str,
        wrap_row: usize,
        segment: &WrapSegment,
    ) -> Option<Cow<'_, Splices>> {
        let typed = self.replace.editor.text();
        match self.state.preview_splices.row(view, typed, wrap_row) {
            Some(memo) => memo.map(Cow::Borrowed),
            None => self.row_splices(content, segment).map(Cow::Owned),
        }
    }

    // The splices `apply` makes into `segment`'s row, or None when a match
    // there crosses spans or touches substituted text: only the whole row
    // tells whether that one splices.
    fn row_splices(&self, content: &str, segment: &WrapSegment) -> Option<Splices> {
        let spans = &segment.spans;
        let mut splices = Splices::default();
        let (Some(first), Some(last)) = (spans.first(), spans.last()) else {
            return Some(splices);
        };
        let row = first.range().start..last.range().end;
        let begin = self.state.matches.partition_point(|m| m.end <= row.start);
        let mut shift = 0isize;
        let mut walked = ColumnStop::default();
        let typed = self.replace.editor.text();
        let constant = self.matcher.replaces_literally().then_some(typed);
        let constant_width = constant
            .filter(|text| !text.contains('\t'))
            .map(|text| drawn_width(text, 0));
        let in_row = self.state.matches.get(begin..).unwrap_or_default();
        for range in in_row.iter().take_while(|m| m.start < row.end) {
            if range.start < row.start || range.end > row.end {
                continue;
            }
            let span = enclosing_identical_span(spans, range)?;
            let local = range.start - span.range().start..range.end - span.range().start;
            let Some(source_width) = self_drawn_width(span.text(content), local) else {
                continue;
            };
            let replacement = match constant {
                Some(text) => Cow::Borrowed(text),
                None => match self.matcher.replacement_at(content, range, typed) {
                    Some(text) => Cow::Owned(text),
                    None => continue,
                },
            };
            let replacement_width = if replacement.is_empty() {
                source_width
            } else if let Some(width) = constant_width {
                width
            } else {
                let mut text_col = 0;
                if replacement.contains('\t') {
                    walked = segment.columns(content).boundary_at_or_past_offset(
                        content,
                        spans,
                        walked,
                        range.start,
                    );
                    text_col = walked.cells.saturating_add_signed(shift);
                }
                drawn_width(&replacement, text_col)
            };
            shift += replacement_width as isize - source_width as isize;
            splices.push(range.clone(), shift);
        }
        Some(splices)
    }
}

pub(crate) fn sync_splices(app: &mut App) {
    let Some(view) = app.active_doc().view.clone() else {
        return;
    };
    let doc = app.active_doc();
    let Some(preview) = preview(app, doc) else {
        if let Some(state) = app.find_mut() {
            state.preview_splices = PreviewSplices::default();
        }
        return;
    };
    let typed = preview.replace.editor.text();
    let memo = &preview.state.preview_splices;
    let fresh = memo.is_for(&view, typed);
    let content = doc.buffer().content();
    let missing: Vec<(usize, Option<Splices>)> =
        crate::viewport::visible_rows(view.display.rows(), &doc.viewport)
            .filter_map(|row| windowed_segment(&view, row).map(|segment| (row.wrap_row, segment)))
            .filter(|&(wrap_row, _)| !fresh || !memo.holds(wrap_row))
            .map(|(wrap_row, segment)| (wrap_row, preview.row_splices(content, segment)))
            .collect();
    let typed = typed.to_owned();
    let Some(state) = app.find_mut() else {
        return;
    };
    if !fresh {
        state.preview_splices = PreviewSplices::new(view, typed);
    }
    state.preview_splices.extend(missing);
}

fn enclosing_identical_span<'a>(
    spans: &'a [SyntaxSpan],
    range: &Range<usize>,
) -> Option<&'a SyntaxSpan> {
    let at = spans.partition_point(|span| span.range().end <= range.start);
    let inserted_before = at
        .checked_sub(1)
        .and_then(|before| spans.get(before))
        .is_some_and(|span| span.range().is_empty() && span.range().start == range.start);
    let span = spans.get(at).filter(|_| !inserted_before)?;
    let encloses = span.range().start <= range.start && range.end <= span.range().end;
    (encloses && matches!(span, SyntaxSpan::Identical { .. })).then_some(span)
}

fn self_drawn_width(text: &str, local: Range<usize>) -> Option<usize> {
    let boundary = |at: usize| {
        GraphemeCursor::new(at, text.len(), true)
            .is_boundary(text, 0)
            .unwrap_or(false)
    };
    let source = text.get(local.clone())?;
    let ascii_before = local.start == 0
        || text
            .as_bytes()
            .get(local.start - 1)
            .is_some_and(u8::is_ascii);
    let ascii_after = text.as_bytes().get(local.end).is_none_or(u8::is_ascii);
    if ascii_before && ascii_after && source.bytes().all(|byte| (b' '..=b'~').contains(&byte)) {
        return Some(source.len());
    }
    if !boundary(local.start) || !boundary(local.end) {
        return None;
    }
    let mut cells = Vec::new();
    let mut visual_col = 0;
    for grapheme in source.graphemes(true) {
        push_grapheme_cells(
            &mut cells,
            &mut visual_col,
            grapheme,
            None,
            Style::default(),
        );
    }
    let drawn: String = cells.iter().map(|cell| cell.text.as_str()).collect();
    (drawn == source).then_some(visual_col)
}

fn drawn_width(text: &str, text_col: usize) -> usize {
    let mut cells = Vec::new();
    let mut visual_col = text_col;
    for grapheme in text.graphemes(true) {
        push_grapheme_cells(
            &mut cells,
            &mut visual_col,
            grapheme,
            None,
            Style::default(),
        );
    }
    visual_col - text_col
}

pub(super) fn apply(
    rows: &mut [Vec<Cell>],
    windows: &[RowWindow],
    preview: &Preview<'_>,
    app: &App,
    doc: &Document,
    view: &ViewSnapshots,
) {
    let Preview {
        state,
        replace,
        matcher,
    } = preview;
    let Some(window) = super::overlay::visible_byte_range(rows) else {
        return;
    };
    let content = doc.buffer().content();
    let boxed: Vec<bool> = crate::row_meta::row_meta(view, app)
        .iter()
        .map(|meta| meta.boxed)
        .collect();
    let bounds = row_offset_bounds(rows);
    let current = state.current.and_then(|idx| state.matches.get(idx));
    for range in state.matches_within(window) {
        let Some(source) = content.get(range.clone()) else {
            continue;
        };
        let Some((row_idx, span)) = locate(rows, &bounds, range, source) else {
            continue;
        };
        if boxed.get(row_idx).copied().unwrap_or(false) {
            continue;
        }
        let Some(replacement) = matcher.replacement_at(content, range, replace.editor.text())
        else {
            continue;
        };
        let tint = if current == Some(range) {
            app.theme.chrome.replace_preview_current_bg
        } else {
            app.theme.chrome.replace_preview_bg
        };
        let first_col = windows
            .get(row_idx)
            .map_or(0, |window| window.spliced_origin());
        if let Some(row) = rows.get_mut(row_idx) {
            splice(row, span, range.start, first_col, &replacement, tint);
        }
    }
}

fn row_offset_bounds(rows: &[Vec<Cell>]) -> Vec<Option<Range<usize>>> {
    rows.iter()
        .map(|row| {
            let mut bounds: Option<Range<usize>> = None;
            for offset in row.iter().filter_map(|cell| cell.buf_offset) {
                let offset = offset as usize;
                bounds = Some(match bounds {
                    None => offset..offset + 1,
                    Some(b) => b.start.min(offset)..b.end.max(offset + 1),
                });
            }
            bounds
        })
        .collect()
}

fn locate(
    rows: &[Vec<Cell>],
    bounds: &[Option<Range<usize>>],
    range: &Range<usize>,
    source: &str,
) -> Option<(usize, Range<usize>)> {
    let mut found: Option<(usize, Range<usize>)> = None;
    for (row_idx, row) in rows.iter().enumerate() {
        let overlaps = bounds
            .get(row_idx)
            .and_then(Option::as_ref)
            .is_some_and(|b| b.start < range.end && b.end > range.start);
        if !overlaps {
            continue;
        }
        let span = contiguous_span(row, range)?;
        if found.is_some() {
            return None;
        }
        found = Some((row_idx, span));
    }
    let (row_idx, span) = found?;
    let text: String = rows
        .get(row_idx)?
        .get(span.clone())?
        .iter()
        .map(|cell| cell.text.as_str())
        .collect();
    (text == source).then_some((row_idx, span))
}

fn contiguous_span(row: &[Cell], range: &Range<usize>) -> Option<Range<usize>> {
    let mut span: Option<Range<usize>> = None;
    for (cell_idx, cell) in row.iter().enumerate() {
        let inside = cell
            .buf_offset
            .is_some_and(|offset| range.contains(&(offset as usize)));
        if !inside {
            continue;
        }
        span = Some(match span {
            None => cell_idx..cell_idx + 1,
            Some(span) if span.end == cell_idx => span.start..cell_idx + 1,
            Some(_) => return None,
        });
    }
    span
}

// `first_col` is the column of the row's first cell, which a window that
// starts past column 0 moves right.
fn splice(
    row: &mut Vec<Cell>,
    span: Range<usize>,
    start: usize,
    first_col: usize,
    replacement: &str,
    tint: Style,
) {
    let offset = u32::try_from(start).ok();
    assert_invariant!(offset.is_some(), || format!(
        "preview byte offset {start} exceeds the cell offset range"
    ));
    let base = row
        .get(span.start)
        .map_or_else(Style::default, |cell| cell.style);
    let style = base.patch(tint);
    let cells = if replacement.is_empty() {
        let width: usize = row.get(span.clone()).map_or(0, |cells| {
            cells.iter().map(|cell| usize::from(cell.width)).sum()
        });
        vec![
            Cell {
                text: " ".into(),
                width: 1,
                style,
                buf_offset: offset,
            };
            width
        ]
    } else {
        let before: usize = row.get(..span.start).map_or(0, |cells| {
            cells.iter().map(|cell| usize::from(cell.width)).sum()
        });
        let mut visual_col = first_col + before;
        let mut cells = Vec::new();
        for grapheme in replacement.graphemes(true) {
            push_grapheme_cells(&mut cells, &mut visual_col, grapheme, offset, style);
        }
        cells
    };
    row.splice(span, cells);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
#[path = "replace_preview_tests.rs"]
mod tests;
