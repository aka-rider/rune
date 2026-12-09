//! A table inside a blockquote never overflows the pane, at any width: the
//! layout choice (Grid, Wrapped, Pivoted) and the rows it produces fit the
//! cells the pane has, whatever the quote nesting.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod table_render_common;

use rune_md::emit::emit;
use rune_md::snapshot::DisplaySnapshot;
use rune_syntax::wrap::WrapMap;
use table_render_common::{display_width, synced};

const WIDTHS: std::ops::RangeInclusive<u16> = 8..=70;
const LONG: &str = "alpha beta gamma delta epsilon zeta eta theta iota kappa";

fn rows_with_decor_at(content: &str, width: u16) -> Vec<(usize, String)> {
    let (buf, doc) = synced(content, 0, false);
    let (lines, _snap) = emit(buf.content(), doc.blocks(), width);
    let wrap = WrapMap::new(width).sync(buf.content(), &lines);
    let display = DisplaySnapshot::from_wrap(&wrap).expand_tables(&wrap);
    display
        .rows()
        .iter()
        .map(|r| {
            let text: String = r.spans.iter().map(|s| s.text(buf.content())).collect();
            let decor = r.decor.as_ref().map_or(0, |d| d.cells);
            (decor + display_width(&text), text)
        })
        .collect()
}

fn table(prefix: &str, cells: &[&str]) -> String {
    let row = |cells: Vec<&str>| format!("{prefix}| {} |\n", cells.join(" | "));
    let header: Vec<String> = (1..=cells.len()).map(|n| format!("h{n}")).collect();
    format!(
        "{}{prefix}| {} |\n{}",
        row(header.iter().map(String::as_str).collect()),
        vec!["---"; cells.len()].join(" | "),
        row(cells.to_vec()),
    )
}

fn is_boxed(text: &str) -> bool {
    text.trim_start().starts_with(['┌', '│', '├', '└'])
}

fn assert_fits_at_every_width(content: &str) -> usize {
    let mut boxed_widths = 0;
    for width in WIDTHS {
        let rows = rows_with_decor_at(content, width);
        for (cells, text) in &rows {
            assert!(
                *cells <= width as usize,
                "{text:?} is {cells} cells wide in a {width}-cell pane: {rows:#?}"
            );
        }
        boxed_widths += usize::from(rows.iter().any(|(_, text)| is_boxed(text)));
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
