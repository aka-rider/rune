//! Caret rows: where a caret can sit on screen, row by row. Every place a
//! caret is drawn (`place`) and every row a vertical motion can reach
//! (`step`) come from the same mapping, so a caret row's stops are exactly
//! the offsets that draw on that row: a step to another caret row always
//! changes the caret's offset, and the caret always shows on the row it
//! stepped to.

use std::num::NonZeroUsize;

use rune_core::assert_invariant;
use rune_core::buffer::Buffer;
use rune_core::coords::{BufferOffset, BufferPoint, DisplayRow, VisualCol, WrapPoint, WrapRow};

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

/// Where a vertical step landed: the offset in the view it was measured in,
/// and how to find the same caret row again once the landing reflows its
/// line, for `CaretRows::land`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Landing {
    pub offset: BufferOffset,
    line: usize,
    direction: Direction,
    anchor: Anchor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Anchor {
    /// The step stayed on the origin's line, `rows` caret rows away.
    Within {
        origin: BufferOffset,
        rows: NonZeroUsize,
    },
    /// The step entered another line, `rows` caret rows past the side it
    /// entered from.
    Entered { rows: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// A caret row exists that way; the landing's offset differs from the
    /// offset the step started at.
    To(Landing),
    /// No caret row exists that way.
    Edge,
}

#[derive(Clone, Copy, Debug)]
struct Stop {
    col: usize,
    offset: usize,
}

#[derive(Debug)]
struct Row {
    wrap_row: usize,
    first: Stop,
    rest: Vec<Stop>,
}

impl Row {
    /// A caret row has at least one stop; `None` is a wrap row no offset draws on.
    fn new(wrap_row: usize, stops: &[Stop]) -> Option<Row> {
        let (&first, rest) = stops.split_first()?;
        Some(Row {
            wrap_row,
            first,
            rest: rest.to_vec(),
        })
    }

    /// The last stop at or before `desired`, else the first.
    fn pick(&self, desired: VisualCol) -> BufferOffset {
        let stop = std::iter::once(self.first)
            .chain(self.rest.iter().copied())
            .take_while(|s| s.col <= desired.0)
            .last()
            .unwrap_or(self.first);
        BufferOffset(stop.offset)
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

    /// Moves `rows` caret rows from `from`, or as many as exist that way.
    pub fn step(
        &self,
        from: BufferOffset,
        desired: VisualCol,
        direction: Direction,
        rows: NonZeroUsize,
    ) -> Step {
        let origin_line = self.buf.offset_to_line_col(from.get()).line;
        let mut line = origin_line;
        let mut line_rows = self.line_rows(line);
        let mut index = self.row_index(&line_rows, from);
        let mut moved = 0usize;
        let mut landed = (origin_line, index);
        while moved < rows.get() {
            let next = match direction {
                Direction::Down if index + 1 < line_rows.len() => Some((line, index + 1)),
                Direction::Down => (line + 1 < self.buf.line_count()).then_some((line + 1, 0)),
                Direction::Up if index > 0 => Some((line, index - 1)),
                Direction::Up => line.checked_sub(1).map(|above| (above, usize::MAX)),
            };
            let Some((next_line, next_index)) = next else {
                break;
            };
            if next_line != line {
                line = next_line;
                line_rows = self.line_rows(line);
            }
            if line_rows.is_empty() {
                // A line that draws no caret row is not a stop; walk past it.
                index = 0;
                continue;
            }
            index = next_index.min(line_rows.len() - 1);
            moved += 1;
            landed = (line, index);
        }
        let Some(moved) = NonZeroUsize::new(moved) else {
            return Step::Edge;
        };
        let (landed_line, index) = landed;
        let line_rows = if landed_line == line {
            line_rows
        } else {
            self.line_rows(landed_line)
        };
        let line = landed_line;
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
        let anchor = if line == origin_line {
            Anchor::Within {
                origin: from,
                rows: moved,
            }
        } else {
            Anchor::Entered {
                rows: match direction {
                    Direction::Down => index,
                    Direction::Up => line_rows.len() - 1 - index,
                },
            }
        };
        Step::To(Landing {
            offset,
            line,
            direction,
            anchor,
        })
    }

    /// Re-resolves `landing` in this view. A step that stayed on the
    /// origin's line is taken again from the origin, since that line now
    /// lays out around the caret; a step that entered another line lands
    /// `rows` caret rows past the side it entered from, at the stop nearest
    /// `desired`. Never returns the origin.
    pub fn land(&self, landing: Landing, desired: VisualCol) -> BufferOffset {
        let rows_past_entry = match landing.anchor {
            Anchor::Within { origin, rows } => {
                return match self.step(origin, desired, landing.direction, rows) {
                    Step::To(again) => again.offset,
                    Step::Edge => landing.offset,
                };
            }
            Anchor::Entered { rows } => rows,
        };
        let line_rows = self.line_rows(landing.line);
        let last = line_rows.len().saturating_sub(1);
        let index = match landing.direction {
            Direction::Down => rows_past_entry.min(last),
            Direction::Up => last - rows_past_entry.min(last),
        };
        line_rows
            .get(index)
            .map_or(landing.offset, |row| row.pick(desired))
    }

    fn row_index(&self, line_rows: &[Row], offset: BufferOffset) -> usize {
        let here = self.wrap_point(offset.get()).row;
        line_rows
            .iter()
            .rposition(|r| r.wrap_row <= here)
            .unwrap_or(0)
    }

    /// The stop nearest `desired` on `line`'s first caret row.
    pub fn on_line(&self, line: usize, desired: VisualCol) -> BufferOffset {
        let rows = self.line_rows(line);
        assert_invariant!(!rows.is_empty(), || format!("line {line} has no caret row"));
        rows.first().map_or_else(
            || BufferOffset(self.buf.caret_offset(BufferPoint { line, col: 0 })),
            |row| row.pick(desired),
        )
    }

    /// The stop nearest `desired` on the first caret row drawn at or below
    /// `display_row`, else the last caret row of the document.
    pub fn at_or_below(&self, display_row: DisplayRow, desired: VisualCol) -> BufferOffset {
        let wrap_row = self.view.display.display_to_wrap(display_row).0;
        let first_line = self.view.wrap.row_to_model_line(wrap_row);
        let mut last = None;
        for line in first_line..self.buf.line_count() {
            for row in self.line_rows(line) {
                let drawn = self.view.display.wrap_to_display(WrapRow(row.wrap_row));
                if drawn >= display_row {
                    return row.pick(desired);
                }
                last = Some(row);
            }
        }
        last.map_or(BufferOffset(self.buf.len()), |row| row.pick(desired))
    }

    /// The stop nearest `desired` on the last caret row drawn at or above
    /// `display_row`, else the first caret row of the document.
    pub fn at_or_above(&self, display_row: DisplayRow, desired: VisualCol) -> BufferOffset {
        let wrap_row = self.view.display.display_to_wrap(display_row).0;
        let last_line = self.view.wrap.row_to_model_line(wrap_row);
        let mut first = None;
        for line in (0..=last_line).rev() {
            for row in self.line_rows(line).into_iter().rev() {
                let drawn = self.view.display.wrap_to_display(WrapRow(row.wrap_row));
                if drawn <= display_row {
                    return row.pick(desired);
                }
                first = Some(row);
            }
        }
        first.map_or(BufferOffset(0), |row| row.pick(desired))
    }

    fn wrap_point(&self, offset: usize) -> WrapPoint {
        let bp = self.buf.offset_to_line_col(offset);
        let sp = self.view.syntax.buffer_to_syntax(bp);
        self.view.wrap.syntax_to_wrap(sp)
    }

    /// `line`'s caret rows in display order, each with its stops sorted by
    /// column. Candidates are every cluster boundary of every wrap row of
    /// the line, mapped to the buffer offset a caret takes there, plus the
    /// line's own end, which `End` reaches and a boundary misses when the
    /// line ends in a byte the view does not draw (a lone `\r`). Each
    /// offset joins the row `place` draws it on, never the row it was found
    /// on; where several draw in one cell, the line's end wins, else the
    /// first. A wrap row no offset draws on (a rendered table's extra rows)
    /// is not a caret row.
    fn line_rows(&self, line: usize) -> Vec<Row> {
        let wrap = &self.view.wrap;
        let content = self.buf.content();
        let first = wrap.model_line_to_first_row(line);
        let columns: Vec<(usize, Vec<(usize, usize)>)> = (first..wrap.total_rows())
            .take_while(|&r| wrap.row_to_model_line(r) == line)
            .map(|r| (r, wrap.cluster_columns(content, r)))
            .collect();
        let mut stops: Vec<Vec<Stop>> = columns.iter().map(|_| Vec::new()).collect();
        let line_end = self.buf.caret_offset(BufferPoint {
            line,
            col: usize::MAX,
        });
        let boundaries = columns.iter().flat_map(|(wrap_row, boundaries)| {
            boundaries.iter().map(|&(byte, _)| {
                let sp = wrap.wrap_to_syntax(
                    content,
                    WrapPoint {
                        row: *wrap_row,
                        col: byte,
                    },
                );
                self.buf.caret_offset(self.view.syntax.syntax_to_buffer(sp))
            })
        });
        for offset in std::iter::once(line_end).chain(boundaries) {
            let at = self.wrap_point(offset);
            let Some(index) = columns.iter().position(|(r, _)| *r == at.row) else {
                continue;
            };
            let col = columns.get(index).map_or(0, |(_, b)| {
                let first_at_or_past = b.partition_point(|&(byte, _)| byte < at.col);
                b.get(first_at_or_past)
                    .or(b.last())
                    .map_or(0, |&(_, cells)| cells)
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
            .filter_map(|(&(wrap_row, _), stops)| Row::new(wrap_row, stops))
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
