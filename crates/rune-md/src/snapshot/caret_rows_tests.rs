use super::*;
use crate::element::doc::{DocMachine, ViewSnapshots};
use rune_core::cursor::CursorSet;

const MIXED: &str = "# Heading that wraps at narrow widths\n\n\
    | Name | Description |\n| --- | --- |\n| Alpha | a long description that wraps |\n\n\
    > quoted\n>\n> more\n\n---\n\n```\ncode\n```\n\
    text with a [link](https://example.com/long) inside\n";

fn view(content: &str, caret: usize, width: u16) -> (Buffer, ViewSnapshots) {
    let buf = Buffer::new(content);
    let mut doc = DocMachine::new();
    doc.set_reveal_mode(true.into());
    doc.set_width(width);
    doc.sync_content(&buf);
    doc.sync_cursors(&buf, &CursorSet::new(caret), &[]);
    let view = doc.snapshot(&buf);
    (buf, view)
}

fn offsets(buf: &Buffer) -> impl Iterator<Item = usize> + '_ {
    (0..=buf.len()).filter(|&o| buf.content().is_char_boundary(o))
}

const ONE: NonZeroUsize = NonZeroUsize::MIN;

// A table that pivots into wrapped "Label: Value" records at narrow widths, and
// one inside a list item, whose extra rows own no source and carry an indent.
const PIVOT_AND_INDENT: &str = "| Name | Description | Notes |\n| --- | --- | --- |\n\
    | Alpha | a long description that wraps | and some notes that wrap too |\n\n\
    - item\n\n  | h1 | h2 |\n  | --- | --- |\n  | a long cell that wraps | b |\n\nafter\n";

fn assert_steps_land_on_caret_rows(content: &str) {
    for width in [6, 10, 16, 30, 80] {
        let (buf, view) = view(content, 0, width);
        let rows = CaretRows::new(&view, &buf);
        let drawn: Vec<DisplayRow> = offsets(&buf).map(|o| rows.place(o).display_row).collect();
        let (first_row, last_row) = (drawn.iter().min().unwrap(), drawn.iter().max().unwrap());
        for from in offsets(&buf) {
            let here = rows.place(from);
            for direction in [Direction::Up, Direction::Down] {
                let Step::To(landing) = rows.step(BufferOffset(from), VisualCol(3), direction, ONE)
                else {
                    let at_the_edge = match direction {
                        Direction::Down => here.display_row == *last_row,
                        Direction::Up => here.display_row == *first_row,
                    };
                    assert!(
                        at_the_edge,
                        "w={width} {direction:?} from {from} ({here:?}) hit an edge with rows beyond"
                    );
                    continue;
                };
                let there = rows.place(landing.offset.get());
                let moved_the_right_way = match direction {
                    Direction::Down => there.display_row > here.display_row,
                    Direction::Up => there.display_row < here.display_row,
                };
                assert!(
                    moved_the_right_way,
                    "w={width} {direction:?} from {from} ({here:?}) landed at {landing:?} ({there:?})"
                );
            }
        }
    }
}

#[test]
fn a_step_lands_on_another_row_that_draws_the_caret() {
    assert_steps_land_on_caret_rows(MIXED);
}

#[test]
fn a_step_through_pivoted_and_indented_table_rows_lands_on_a_row_that_draws_the_caret() {
    assert_steps_land_on_caret_rows(PIVOT_AND_INDENT);
}

#[test]
fn only_the_first_and_last_caret_rows_are_edges() {
    let (buf, view) = view(MIXED, 0, 10);
    let rows = CaretRows::new(&view, &buf);
    assert_eq!(
        rows.step(BufferOffset(0), VisualCol(0), Direction::Up, ONE),
        Step::Edge
    );
    assert_eq!(
        rows.step(BufferOffset(buf.len()), VisualCol(0), Direction::Down, ONE),
        Step::Edge
    );
    let second_row = rows.step(BufferOffset(0), VisualCol(0), Direction::Down, ONE);
    assert!(matches!(second_row, Step::To(_)));
}

#[test]
fn a_rendered_wrapped_table_line_is_one_caret_row() {
    let content =
        "x\n\n| Name | Description |\n| --- | --- |\n| Alpha | a long description that wraps |\n";
    let (buf, view) = view(content, 0, 24);
    let rows = CaretRows::new(&view, &buf);
    let line = 4;
    let start = buf.line_start(line).unwrap();
    let end = buf.line_content_end(line).unwrap();
    assert!(
        view.wrap
            .segments()
            .iter()
            .filter(|s| s.model_line == line)
            .count()
            > 1,
        "fixture must wrap the rendered body line"
    );
    let first = rows.place(start).display_row;
    for offset in start..=end {
        assert_eq!(rows.place(offset).display_row, first);
    }
}

#[test]
fn a_page_step_stops_at_the_last_caret_row() {
    let content = "a\nb\nc\n";
    let (buf, view) = view(content, 0, 80);
    let rows = CaretRows::new(&view, &buf);
    let Step::To(landing) = rows.step(
        BufferOffset(0),
        VisualCol(0),
        Direction::Down,
        NonZeroUsize::new(50).unwrap(),
    ) else {
        panic!("rows exist below");
    };
    assert_eq!(landing.offset, BufferOffset(content.len()));
}

#[test]
fn landing_again_in_a_reflowed_view_keeps_the_entry_side() {
    let table = "| h | i |\n| --- | --- |\n| b | a long cell that wraps |\n";
    let content = format!("{table}after\n");
    let after = content.find("after").unwrap();
    let (buf, before) = view(&content, after, 12);
    let Step::To(landing) =
        CaretRows::new(&before, &buf).step(BufferOffset(after), VisualCol(0), Direction::Up, ONE)
    else {
        panic!("the table is above");
    };
    let (_, revealed) = view(&content, landing.offset.get(), 12);
    let rows = CaretRows::new(&revealed, &buf);

    let landed = rows.land(landing, VisualCol(0));

    let last_line_end = buf.line_content_end(2).unwrap();
    assert_eq!(
        rows.place(landed.get()).display_row,
        rows.place(last_line_end).display_row,
        "Up from below lands on the last row of the revealed line"
    );
}
