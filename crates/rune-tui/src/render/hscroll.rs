use rune_md::element::doc::ViewSnapshots;
use rune_md::snapshot::SnapshotRow;
use rune_syntax::wrap::{ColumnStop, WrapSegment};

use super::Cell;
use super::cell::segment_window;
use super::decor::{decor_cell_width, decor_row_cells};
use super::splices::Splices;
use crate::theme::Theme;
use crate::viewport::Viewport;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowWindow {
    Pinned,
    Columns { origin: usize, shift: isize },
}

impl RowWindow {
    pub(super) const WHOLE: RowWindow = RowWindow::Columns {
        origin: 0,
        shift: 0,
    };

    pub(super) fn origin(self) -> usize {
        match self {
            RowWindow::Pinned => 0,
            RowWindow::Columns { origin, .. } => origin,
        }
    }

    pub(super) fn spliced_origin(self) -> usize {
        match self {
            RowWindow::Pinned => 0,
            RowWindow::Columns { origin, shift } => origin.saturating_add_signed(shift),
        }
    }
}

pub(super) fn right_edge(viewport: &Viewport) -> usize {
    usize::from(viewport.width).saturating_add(viewport.scroll_col.0)
}

pub(super) fn spans_the_viewport(row: &SnapshotRow) -> bool {
    row.image.is_some() || row.decor.as_ref().is_some_and(|decor| decor.is_rule)
}

pub(super) fn windowed_segment<'v>(
    view: &'v ViewSnapshots,
    row: &SnapshotRow,
) -> Option<&'v WrapSegment> {
    if spans_the_viewport(row) {
        return None;
    }
    view.wrap
        .segments()
        .get(row.wrap_row)
        .filter(|segment| !row.synthetic && segment.table.is_none())
}

// The cells of the columns `viewport` shows, starting from the column index
// stop before its left edge: the cells between that stop and the edge
// stay, so the passes keyed by column see the same cells they would on the
// whole row, offset by the window's origin. `splices` widen or narrow the
// row once the replace preview is in place, so the edges are found in
// spliced columns and never cut a spliced match.
pub(super) fn window_cells(
    theme: &Theme,
    content: &str,
    row: &SnapshotRow,
    segment: &WrapSegment,
    viewport: &Viewport,
    splices: &Splices,
) -> (Vec<Cell>, RowWindow) {
    let decor = usize::from(decor_cell_width(row));
    let scroll = viewport.scroll_col.0;
    let spans = &segment.spans;
    let spliced_col = |stop: &ColumnStop| {
        stop.cells
            .saturating_add_signed(splices.shift_at(stop.offset(spans)))
    };
    let mut from = if scroll > decor {
        segment
            .columns(content)
            .last_stop_where(|stop| spliced_col(stop) < scroll - decor)
    } else {
        ColumnStop::default()
    };
    while let Some(start) = splices.start_around(from.offset(spans)) {
        from = segment
            .columns(content)
            .last_stop_where(|stop| stop.offset(spans) <= start);
    }
    let limit = right_edge(viewport).saturating_sub(decor);
    let done = |byte: usize, col: usize| {
        splices.start_around(byte).is_none()
            && col.saturating_add_signed(splices.shift_at(byte)) >= limit
    };
    let mut cells = Vec::new();
    if from == ColumnStop::default() {
        cells = decor_row_cells(theme, row);
        segment_window(&mut cells, theme, content, spans, from, done);
        return (cells, RowWindow::WHOLE);
    }
    segment_window(&mut cells, theme, content, spans, from, done);
    let origin = decor + from.cells;
    let shift = splices.shift_at(from.offset(spans));
    (cells, RowWindow::Columns { origin, shift })
}

pub(super) fn scroll_columns(rows: &mut [Vec<Cell>], windows: &[RowWindow], scroll_col: usize) {
    for (cells, window) in rows.iter_mut().zip(windows) {
        if let RowWindow::Columns { .. } = window {
            drop_leading_columns(cells, scroll_col.saturating_sub(window.spliced_origin()));
        }
    }
}

fn drop_leading_columns(cells: &mut Vec<Cell>, columns: usize) {
    if columns == 0 {
        return;
    }
    let mut acc = 0usize;
    let mut kept = Vec::with_capacity(cells.len());
    for cell in cells.drain(..) {
        let width = usize::from(cell.width);
        if acc >= columns {
            kept.push(cell);
        } else if acc + width > columns {
            for _ in 0..acc + width - columns {
                kept.push(Cell {
                    text: " ".into(),
                    width: 1,
                    style: cell.style,
                    buf_offset: cell.buf_offset,
                });
            }
        }
        acc += width;
    }
    *cells = kept;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use ratatui::style::Style;
    use rune_core::coords::VisualCol;

    use super::*;

    fn cell(text: &str, width: u8, buf_offset: u32) -> Cell {
        Cell {
            text: text.into(),
            width,
            style: Style::default(),
            buf_offset: Some(buf_offset),
        }
    }

    fn texts(cells: &[Cell]) -> String {
        cells.iter().map(|c| c.text.as_str()).collect()
    }

    #[test]
    fn the_right_edge_does_not_saturate_for_a_scroll_past_the_u16_range() {
        let viewport = Viewport {
            width: 80,
            scroll_col: VisualCol(70_000),
            ..Viewport::default()
        };
        assert_eq!(right_edge(&viewport), 70_080);
    }

    #[test]
    fn leading_columns_are_dropped_by_cell_width() {
        let mut cells = vec![cell("a", 1, 0), cell("b", 1, 1), cell("c", 1, 2)];
        drop_leading_columns(&mut cells, 2);
        assert_eq!(texts(&cells), "c");
    }

    #[test]
    fn a_wide_cell_cut_in_half_leaves_one_blank_column_that_keeps_its_offset() {
        let mut cells = vec![cell("a", 1, 0), cell("\u{4f60}", 2, 1), cell("b", 1, 4)];
        drop_leading_columns(&mut cells, 2);
        assert_eq!(texts(&cells), " b");
        assert_eq!(cells[0].width, 1);
        assert_eq!(cells[0].buf_offset, Some(1));
    }

    #[test]
    fn scrolling_past_the_end_of_a_short_row_leaves_it_empty() {
        let mut cells = vec![cell("a", 1, 0)];
        drop_leading_columns(&mut cells, 9);
        assert!(cells.is_empty());
    }

    #[test]
    fn a_zero_width_cell_at_the_cut_travels_with_the_cell_after_it() {
        let mut cells = vec![cell("a", 1, 0), cell("\u{200b}", 0, 1), cell("b", 1, 4)];
        drop_leading_columns(&mut cells, 1);
        assert_eq!(texts(&cells), "\u{200b}b");
    }
}
