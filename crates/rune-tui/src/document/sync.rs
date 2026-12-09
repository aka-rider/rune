use std::collections::HashMap;

use rune_core::buffer::Buffer;
use rune_core::coords::{BufferOffset, DisplayRow, VisualCol, WrapRow};
use rune_core::cursor::{Cursor, CursorId, CursorSet};
use rune_md::element::doc::ViewSnapshots;
use rune_md::snapshot::CaretRows;
use rune_syntax::wrap::WrapMode;
use unicode_segmentation::UnicodeSegmentation;

use super::Document;
use crate::viewport::{ColDetach, ScrollMode};

pub(crate) struct CaretCell {
    pub wrap_row: WrapRow,
    pub display_row: DisplayRow,
    pub col: VisualCol,
}

pub(crate) fn caret_cell(view: &ViewSnapshots, buf: &Buffer, offset: usize) -> CaretCell {
    let place = CaretRows::new(view, buf).place(offset);
    let decor_width = view
        .display
        .rows()
        .get(place.display_row.0)
        .map_or(0, crate::render::decor::decor_cell_width) as usize;
    CaretCell {
        wrap_row: place.wrap_row,
        display_row: place.display_row,
        col: VisualCol(place.col.0 + decor_width),
    }
}

pub(super) fn revealed_by_change(
    old: &CursorSet,
    next: &CursorSet,
    previous: CursorId,
) -> CursorId {
    let before: HashMap<CursorId, (BufferOffset, BufferOffset)> = old
        .all()
        .iter()
        .map(|o| (o.id, (o.position, o.anchor)))
        .collect();
    let moved: Vec<&Cursor> = next
        .all()
        .iter()
        .filter(|c| {
            before
                .get(&c.id)
                .is_none_or(|&was| was != (c.position, c.anchor))
        })
        .collect();
    let primary = next.primary();
    if moved.is_empty() {
        return previous;
    }
    if moved.iter().any(|c| c.id == primary.id) {
        return primary.id;
    }
    moved.last().map_or(primary.id, |c| c.id)
}

fn row_width(view: &ViewSnapshots, row: &rune_md::snapshot::SnapshotRow, content: &str) -> usize {
    let decor = crate::render::decor::decor_cell_width(row) as usize;
    let text: usize = if row.synthetic {
        row.spans
            .iter()
            .flat_map(|span| span.text(content).graphemes(true))
            .map(rune_syntax::wrap::grapheme_width)
            .sum()
    } else {
        view.wrap.visual_col(content, row.wrap_row, usize::MAX)
    };
    decor + text
}

impl Document {
    pub fn view(&mut self) -> ViewSnapshots {
        self.doc.set_reveal_mode(self.reveals_under_cursor().into());
        self.sync_catalogue();
        self.doc.set_icons(self.icons.clone());
        self.doc.set_width(self.viewport.width);
        self.doc.set_wrap_mode(self.wrap_mode());
        if let Some(image) = self.image() {
            let (width, rows) = match &image.status {
                crate::graphics::ImageStatus::Live { cells, .. } => (cells.cols, cells.rows),
                _ => (0, crate::render::image::INFO_CARD_ROWS),
            };
            self.doc.set_image_document_dims(width, rows);
        }
        let embed_dims = self
            .embeds()
            .map_or_default(crate::graphics::EmbedSet::to_image_dims);
        self.doc.set_embed_dims(embed_dims);
        let reveal_offsets = self.reveal_probe_offsets();
        self.doc
            .sync_cursors(&self.buffer, &self.cursors, &reveal_offsets);
        self.doc.snapshot(&self.buffer)
    }

    pub fn measure_desired_cols(&mut self) {
        let view = self.view();
        let caret_rows = CaretRows::new(&view, &self.buffer);
        let measured = self.cursors.map(|c| Cursor {
            desired_col: caret_rows.place(c.position.get()).col,
            ..c
        });
        self.seat_cursors(measured);
    }

    pub fn select_range(&mut self, start: usize, end: usize) {
        let id = self.cursors.primary().id;
        let selected = Cursor {
            position: BufferOffset(end),
            anchor: BufferOffset(start),
            desired_col: VisualCol(0),
            id,
        };
        self.move_cursors_closing_undo_group(CursorSet::new_from(&[selected]));
        self.measure_desired_cols();
    }

    pub fn wrap_mode(&self) -> WrapMode {
        if self.is_read_only() {
            WrapMode::Soft
        } else {
            self.viewport.wrap_mode
        }
    }

    fn reveal_probe_offsets(&self) -> Vec<usize> {
        let mut offsets = self.search_reveal_offsets.clone();
        if self.has_insertion_point() {
            let content = self.buffer.content();
            for (open, close) in rune_core::bracket::cursor_bracket_pairs(content, &self.cursors) {
                offsets.push(open);
                offsets.push(close);
            }
        }
        offsets
    }

    pub fn sync_catalogue(&mut self) {
        let built_before = self.doc.built_version();
        self.doc.sync_content(&self.buffer);
        if self.doc.built_version() != built_before {
            self.catalogue =
                rune_md::catalogue::catalogue(self.buffer.content(), self.doc.blocks());
        }
    }

    pub fn scroll_to_cursor(&mut self, view: &ViewSnapshots) {
        if self.is_read_only() {
            if self.viewport.mode != ScrollMode::EnsureVisible {
                self.viewport.clamp_to_document(view.display.total_rows());
                self.viewport.scroll_col = VisualCol(0);
                return;
            }
            self.viewport.mode = ScrollMode::FollowCursor;
        }
        let caret_offset = self.reveal_cursor().position.get();
        let caret = caret_cell(view, &self.buffer, caret_offset);
        if self.viewport.col_detached != Some(self.col_detach_here(caret_offset)) {
            self.viewport.col_detached = None;
            self.viewport.reconcile_col(self.wrap_mode(), caret.col);
        }
        let display_row = caret.display_row;
        if let Some(target_row) = self
            .viewport
            .reconcile(display_row, view.display.total_rows())
        {
            self.snap_cursor_into_view(view, display_row, target_row);
            if self.viewport.col_detached.is_some() {
                self.detach_col();
            }
        }
    }

    pub fn scroll_columns(&mut self, delta: isize) {
        if self.wrap_mode() == WrapMode::Soft {
            return;
        }
        let view = self.view();
        let content = self.buffer.content();
        let widest = crate::viewport::visible_rows(view.display.rows(), &self.viewport)
            .map(|row| row_width(&view, row, content))
            .max()
            .unwrap_or(0);
        let col = self.viewport.scroll_col.0.saturating_add_signed(delta);
        self.viewport.scroll_col = VisualCol(col.min(widest.saturating_sub(1)));
        self.detach_col();
    }

    fn col_detach_here(&self, caret: usize) -> ColDetach {
        ColDetach {
            caret,
            buffer_version: self.buffer.version(),
        }
    }

    fn detach_col(&mut self) {
        let caret = self.reveal_cursor().position.get();
        self.viewport.col_detached = Some(self.col_detach_here(caret));
    }

    fn snap_cursor_into_view(&mut self, view: &ViewSnapshots, from: DisplayRow, edge: DisplayRow) {
        let primary = self.cursors.primary();
        let caret_rows = CaretRows::new(view, &self.buffer);
        let offset = if from < edge {
            caret_rows.at_or_below(edge, primary.desired_col)
        } else {
            caret_rows.at_or_above(edge, primary.desired_col)
        };
        let snapped = Cursor {
            position: offset,
            anchor: offset,
            desired_col: primary.desired_col,
            id: primary.id,
        };
        self.seat_cursors(self.cursors.collapse_to(snapped));
    }

    pub fn sync_without_caret(&mut self) -> ViewSnapshots {
        let view = self.view();
        self.viewport.clamp_to_document(view.display.total_rows());
        view
    }

    pub fn sync(&mut self) -> ViewSnapshots {
        let view = self.view();
        self.scroll_to_cursor(&view);
        let settled = self.view();
        self.scroll_to_cursor(&settled);
        self.view()
    }
}
