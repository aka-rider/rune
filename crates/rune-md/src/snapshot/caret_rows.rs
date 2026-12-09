use rune_core::assert_invariant;
use rune_core::buffer::Buffer;
use rune_core::coords::{
    BufferOffset, BufferPoint, DisplayRow, SyntaxPoint, VisualCol, WrapPoint, WrapRow,
};
use rune_syntax::wrap::ClusterStop;

use super::indexed_row::{IndexedRow, Stop};
use crate::element::doc::ViewSnapshotsInner;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaretPlace {
    pub wrap_row: WrapRow,
    pub display_row: DisplayRow,
    pub col: VisualCol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Landing {
    pub offset: BufferOffset,
    line: usize,
    direction: Direction,
    anchor: Anchor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Anchor {
    Within { origin: BufferOffset },
    Entered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    To(Landing),
    Edge,
}

#[derive(Debug)]
enum Row<'a> {
    Listed {
        wrap_row: usize,
        first: Stop,
        rest: Vec<Stop>,
    },
    Indexed(IndexedRow<'a>),
}

impl Row<'_> {
    fn listed(wrap_row: usize, stops: &[Stop]) -> Option<Row<'static>> {
        let (&first, rest) = stops.split_first()?;
        Some(Row::Listed {
            wrap_row,
            first,
            rest: rest.to_vec(),
        })
    }

    fn wrap_row(&self) -> usize {
        match self {
            Row::Listed { wrap_row, .. } => *wrap_row,
            Row::Indexed(row) => row.wrap_row,
        }
    }

    fn pick(&self, desired: VisualCol) -> BufferOffset {
        match self {
            Row::Listed { first, rest, .. } => {
                let stop = std::iter::once(*first)
                    .chain(rest.iter().copied())
                    .take_while(|s| s.col <= desired.0)
                    .last()
                    .unwrap_or(*first);
                BufferOffset(stop.offset)
            }
            Row::Indexed(row) => row.pick(desired),
        }
    }
}

pub struct CaretRows<'a> {
    view: &'a ViewSnapshotsInner,
    buf: &'a Buffer,
}

impl<'a> CaretRows<'a> {
    pub fn new(view: &'a ViewSnapshotsInner, buf: &'a Buffer) -> CaretRows<'a> {
        CaretRows { view, buf }
    }

    pub fn place(&self, offset: usize) -> CaretPlace {
        let wp = self.wrap_point(offset);
        let col = self
            .view
            .wrap
            .visual_col(self.buf.content(), wp.row, wp.col);
        CaretPlace {
            wrap_row: WrapRow(wp.row),
            display_row: self.view.display.wrap_to_display(WrapRow(wp.row)),
            col: VisualCol(col),
        }
    }

    pub fn step(&self, from: BufferOffset, desired: VisualCol, direction: Direction) -> Step {
        let origin_line = self.buf.offset_to_line_col(from.get()).line;
        let origin_rows = self.line_rows(origin_line);
        let index = self.row_index(&origin_rows, from);
        let within = match direction {
            Direction::Down => index.checked_add(1).filter(|&i| i < origin_rows.len()),
            Direction::Up => index.checked_sub(1),
        };
        let (line, line_rows, index, anchor) = match within {
            Some(index) => (
                origin_line,
                origin_rows,
                index,
                Anchor::Within { origin: from },
            ),
            None => {
                let Some((line, line_rows)) = self.adjacent_line_rows(origin_line, direction)
                else {
                    return Step::Edge;
                };
                let index = Self::entry_index(direction, line_rows.len());
                (line, line_rows, index, Anchor::Entered)
            }
        };
        let Some(row) = line_rows.get(index) else {
            assert_invariant!(false, || format!(
                "a step landed on row {index} of line {line}, which has {} caret rows",
                line_rows.len()
            ));
            return Step::Edge;
        };
        let offset = row.pick(desired);
        assert_invariant!(offset != from, || format!(
            "a step {direction:?} from {from:?} landed on its own offset"
        ));
        Step::To(Landing {
            offset,
            line,
            direction,
            anchor,
        })
    }

    fn adjacent_line_rows(
        &self,
        from: usize,
        direction: Direction,
    ) -> Option<(usize, Vec<Row<'a>>)> {
        let mut line = from;
        loop {
            line = match direction {
                Direction::Down => Some(line + 1).filter(|&l| l < self.buf.line_count())?,
                Direction::Up => line.checked_sub(1)?,
            };
            let rows = self.line_rows(line);
            if !rows.is_empty() {
                return Some((line, rows));
            }
        }
    }

    fn entry_index(direction: Direction, rows: usize) -> usize {
        match direction {
            Direction::Down => 0,
            Direction::Up => rows.saturating_sub(1),
        }
    }

    pub fn land(&self, landing: Landing, desired: VisualCol) -> BufferOffset {
        match landing.anchor {
            // The origin's line now lays out around the caret, so retake the step.
            Anchor::Within { origin } => match self.step(origin, desired, landing.direction) {
                Step::To(again) => again.offset,
                Step::Edge => landing.offset,
            },
            Anchor::Entered => {
                let line_rows = self.line_rows(landing.line);
                line_rows
                    .get(Self::entry_index(landing.direction, line_rows.len()))
                    .map_or(landing.offset, |row| row.pick(desired))
            }
        }
    }

    fn row_index(&self, line_rows: &[Row<'_>], offset: BufferOffset) -> usize {
        let here = self.wrap_point(offset.get()).row;
        line_rows
            .iter()
            .rposition(|r| r.wrap_row() <= here)
            .unwrap_or(0)
    }

    pub fn on_line(&self, line: usize, desired: VisualCol) -> BufferOffset {
        let rows = self.line_rows(line);
        assert_invariant!(!rows.is_empty(), || format!("line {line} has no caret row"));
        rows.first().map_or_else(
            || BufferOffset(self.buf.caret_offset(BufferPoint { line, col: 0 })),
            |row| row.pick(desired),
        )
    }

    pub fn at_or_below(&self, display_row: DisplayRow, desired: VisualCol) -> BufferOffset {
        let wrap_row = self.view.display.display_to_wrap(display_row).0;
        let first_line = self.view.wrap.row_to_model_line(wrap_row);
        let mut last = None;
        for line in first_line..self.buf.line_count() {
            for row in self.line_rows(line) {
                let drawn = self.view.display.wrap_to_display(WrapRow(row.wrap_row()));
                if drawn >= display_row {
                    return row.pick(desired);
                }
                last = Some(row);
            }
        }
        last.map_or(BufferOffset(self.buf.len()), |row| row.pick(desired))
    }

    pub fn at_or_above(&self, display_row: DisplayRow, desired: VisualCol) -> BufferOffset {
        let wrap_row = self.view.display.display_to_wrap(display_row).0;
        let last_line = self.view.wrap.row_to_model_line(wrap_row);
        let mut first = None;
        for line in (0..=last_line).rev() {
            for row in self.line_rows(line).into_iter().rev() {
                let drawn = self.view.display.wrap_to_display(WrapRow(row.wrap_row()));
                if drawn <= display_row {
                    return row.pick(desired);
                }
                first = Some(row);
            }
        }
        first.map_or(BufferOffset(0), |row| row.pick(desired))
    }

    fn wrap_point(&self, offset: usize) -> WrapPoint {
        self.wrap_points(&[offset])
            .first()
            .copied()
            .unwrap_or_default()
    }

    fn wrap_points(&self, offsets: &[usize]) -> Vec<WrapPoint> {
        let points: Vec<SyntaxPoint> = offsets
            .iter()
            .map(|&offset| {
                let bp = self.buf.offset_to_line_col(offset);
                self.view.syntax.buffer_to_syntax(bp)
            })
            .collect();
        self.view.wrap.syntax_to_wrap_many(&points)
    }

    fn line_rows(&self, line: usize) -> Vec<Row<'a>> {
        match self.indexed_row(line) {
            Some(row) => vec![Row::Indexed(row)],
            None => self.listed_rows(line),
        }
    }

    fn indexed_row(&self, line: usize) -> Option<IndexedRow<'a>> {
        IndexedRow::new(self.view, self.buf, line, |segment, wrap_row| {
            let offset = self.buf.caret_offset(BufferPoint {
                line,
                col: usize::MAX,
            });
            let at = self.wrap_point(offset);
            (at.row == wrap_row).then(|| Stop {
                col: segment
                    .columns(self.buf.content())
                    .boundary_at_or_past(self.buf.content(), &segment.spans, at.col)
                    .cells,
                offset,
            })
        })
    }

    fn listed_rows(&self, line: usize) -> Vec<Row<'static>> {
        // Each candidate offset joins the row `place` draws it on, never the row
        // it was found on; the line's end is a candidate because a lone `\r` hides
        // it from every boundary. Where several draw in one cell, the line's end
        // wins, else the first. A wrap row no offset draws on is not a caret row.
        let wrap = &self.view.wrap;
        let content = self.buf.content();
        let first = wrap.model_line_to_first_row(line);
        let columns: Vec<(usize, Vec<ClusterStop>)> = (first..wrap.total_rows())
            .take_while(|&r| wrap.row_to_model_line(r) == line)
            .map(|r| (r, wrap.cluster_stops(content, r)))
            .collect();
        let mut stops: Vec<Vec<Stop>> = columns.iter().map(|_| Vec::new()).collect();
        let line_end = self.buf.caret_offset(BufferPoint {
            line,
            col: usize::MAX,
        });
        let boundaries = columns.iter().flat_map(|(_, boundaries)| {
            boundaries.iter().map(|b| {
                self.buf
                    .caret_offset(self.view.syntax.syntax_to_buffer(b.syntax))
            })
        });
        let offsets: Vec<usize> = std::iter::once(line_end).chain(boundaries).collect();
        for (&offset, at) in offsets.iter().zip(self.wrap_points(&offsets)) {
            let Some(index) = at.row.checked_sub(first).filter(|&i| i < columns.len()) else {
                continue;
            };
            let col = columns.get(index).map_or(0, |(_, b)| {
                let first_at_or_past = b.partition_point(|s| s.byte < at.col);
                b.get(first_at_or_past).or(b.last()).map_or(0, |s| s.cells)
            });
            if let Some(row) = stops.get_mut(index) {
                row.push(Stop { col, offset });
            }
        }
        for row in &mut stops {
            row.sort_by_key(|s| (s.col, s.offset != line_end, s.offset));
            row.dedup_by_key(|s| s.col);
        }
        columns
            .iter()
            .zip(&stops)
            .filter_map(|(&(wrap_row, _), stops)| Row::listed(wrap_row, stops))
            .collect()
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]
#[path = "caret_rows_tests.rs"]
mod tests;
