//! A table inside a blockquote draws the quote bar on every one of its
//! display rows (borders and wrapped continuations included) and never
//! overflows the pane, at any width: the layout choice (Grid, Wrapped,
//! Pivoted) and the rows it produces fit the cells the pane has that the
//! bars have not taken.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod table_render_common;

use table_render_common::{Painted, painted_rows_at, table_with_prefix as table};

const WIDTHS: std::ops::RangeInclusive<u16> = 1..=70;
const BAR_WIDTHS: std::ops::RangeInclusive<u16> = 8..=70;
const LONG: &str = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
const BAR_CELLS: usize = 1;

fn assert_fits_at_every_width(content: &str) -> usize {
    let mut boxed_widths = 0;
    for width in WIDTHS {
        let rows = painted_rows_at(content, width);
        for row in &rows {
            assert!(
                row.cells() <= width as usize,
                "{:?} is {} cells wide in a {width}-cell pane: {:#?}",
                row.text,
                row.cells(),
                rows.iter().map(|r| &r.text).collect::<Vec<_>>()
            );
        }
        boxed_widths += usize::from(rows.iter().any(Painted::is_boxed));
    }
    boxed_widths
}

fn assert_sweep_crosses_between_box_and_pivot(content: &str) {
    let boxed = assert_fits_at_every_width(content);
    assert!(
        boxed > 0 && boxed < WIDTHS.count(),
        "fixture must be boxed at some widths and pivoted at others, was boxed at {boxed}"
    );
}

fn assert_every_table_row_carries_the_bars(content: &str, bars: usize) {
    for width in BAR_WIDTHS {
        let rows = painted_rows_at(content, width);
        let table_rows: Vec<&Painted> = rows.iter().filter(|r| !r.text.is_empty()).collect();
        assert!(!table_rows.is_empty(), "no table rows at {width}");
        for row in table_rows {
            assert_eq!(
                row.decor,
                bars * BAR_CELLS,
                "{:?} lacks its quote bars in a {width}-cell pane: {rows:#?}",
                row.text,
            );
        }
    }
}

#[test]
fn a_quoted_table_fits_at_every_width() {
    assert_sweep_crosses_between_box_and_pivot(&table(
        "> ",
        &["aaaaaaaaaaaa", "bbbbbbbbbbbb", LONG],
    ));
}

#[test]
fn a_doubly_quoted_table_fits_at_every_width() {
    assert_sweep_crosses_between_box_and_pivot(&table(
        "> > ",
        &["aaaaaaaaaaaa", "bbbbbbbbbbbb", LONG],
    ));
}

#[test]
fn a_table_in_a_list_in_a_quote_fits_at_every_width() {
    let content = format!(
        "> - item\n>\n{}",
        table(">   ", &["aaaaaaaaaaaa", "bbbbbbbbbbbb", LONG])
    );
    assert_sweep_crosses_between_box_and_pivot(&content);
}

#[test]
fn a_one_column_quoted_table_fits_at_every_width() {
    assert_sweep_crosses_between_box_and_pivot(&table("> ", &[LONG]));
}

#[test]
fn a_quoted_table_draws_the_quote_bar_on_every_row() {
    for cells in [&["a", "b"][..], &[LONG, LONG][..], &[LONG][..]] {
        assert_every_table_row_carries_the_bars(&table("> ", cells), 1);
    }
}

#[test]
fn a_doubly_quoted_table_draws_both_quote_bars_on_every_row() {
    assert_every_table_row_carries_the_bars(&table("> > ", &[LONG, LONG]), 2);
}

#[test]
fn a_table_in_a_list_in_a_quote_draws_the_quote_bar_on_every_row() {
    let content = format!("> - item\n>\n{}", table(">   ", &[LONG, LONG]));
    for width in BAR_WIDTHS {
        let rows = painted_rows_at(&content, width);
        let below_the_item = rows.iter().skip(1).filter(|r| !r.text.is_empty());
        for row in below_the_item {
            assert_eq!(row.decor, BAR_CELLS, "{:?} at {width}: {rows:#?}", row.text);
        }
    }
}

#[test]
fn a_table_in_a_list_item_fits_at_every_width() {
    let content = format!(
        "- item\n\n{}",
        table("  ", &["aaaaaaaaaaaa", "bbbbbbbbbbbb", LONG])
    );
    assert_sweep_crosses_between_box_and_pivot(&content);
}
