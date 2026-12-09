//! A boxed table never overflows the pane, whatever its column count and
//! the pane width (the frame is `3n + 1` cells: `n + 1` bars and two
//! padding cells per column), and its rows fill the pane up to the cell
//! when the layout is as wide as it may be.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod table_render_common;

use table_render_common::{Painted, painted_rows_at, table_with_prefix as table};

const LONG: &str = "alpha beta gamma delta epsilon zeta eta theta iota kappa";

fn long_cells(columns: usize) -> Vec<&'static str> {
    vec![LONG; columns]
}

#[test]
fn tables_of_any_column_count_fit_at_every_width() {
    for columns in [1, 2, 3, 4, 5, 8, 12] {
        let content = table("", &long_cells(columns));
        for width in 0..=120u16 {
            for row in painted_rows_at(&content, width) {
                assert!(
                    width == 0 || row.cells() <= width as usize,
                    "{columns} columns, {width}-cell pane: {:?} is {} cells wide",
                    row.text,
                    row.cells()
                );
            }
        }
    }
}

#[test]
fn a_one_column_table_boxes_from_16_cells_and_fills_them_exactly() {
    let table = table("", &[LONG]);
    let pivoted = painted_rows_at(&table, 15);
    assert!(pivoted.iter().all(|r| !r.is_boxed()), "{pivoted:#?}");
    let rows = painted_rows_at(&table, 16);
    let boxed: Vec<&Painted> = rows.iter().filter(|r| r.is_boxed()).collect();
    assert!(boxed.len() > 3, "must be boxed: {rows:#?}");
    assert!(
        boxed.iter().all(|r| r.cells() == 16),
        "rows are not 16 cells: {:#?}",
        boxed.iter().map(|r| &r.text).collect::<Vec<_>>()
    );
}

#[test]
fn wrapped_tables_fill_the_whole_pane() {
    for (columns, width) in [(2, 40), (3, 70), (5, 100), (8, 150)] {
        let rows = painted_rows_at(&table("", &long_cells(columns)), width);
        assert!(
            rows.iter().any(Painted::is_boxed),
            "must be boxed: {rows:#?}"
        );
        let widest = rows.iter().map(Painted::cells).max().unwrap();
        assert_eq!(widest, width as usize, "{columns} columns: {rows:#?}");
    }
}
