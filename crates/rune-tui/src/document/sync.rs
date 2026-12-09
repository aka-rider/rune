use rune_core::buffer::Buffer;
use rune_core::coords::{DisplayRow, VisualCol, WrapRow};
use rune_core::cursor::Cursor;
use rune_md::element::doc::ViewSnapshots;
use rune_md::snapshot::CaretRows;
use rune_syntax::wrap::WrapMode;

use super::Document;
use crate::viewport::ScrollMode;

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
        let caret = caret_cell(view, &self.buffer, self.cursors.primary().position.get());
        self.viewport.reconcile_col(self.wrap_mode(), caret.col);
        let display_row = caret.display_row;
        if let Some(target_row) = self
            .viewport
            .reconcile(display_row, view.display.total_rows())
        {
            self.snap_cursor_into_view(view, display_row, target_row);
        }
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
