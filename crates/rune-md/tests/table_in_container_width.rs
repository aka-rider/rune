//! A table inside a container (blockquote, list item, or a mix) renders a
//! box whose every display row, synthesised borders included, is exactly as
//! wide as its content rows. The fuzz catch behind it: a quoted table that
//! had a delimiter row and no body row, `> |---|---|` twice, rendered its
//! delimiter row two cells wider than its borders.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod table_render_common;

use rune_md::emit::emit;
use rune_md::snapshot::DisplaySnapshot;
use rune_syntax::wrap::WrapMap;
use table_render_common::{display_width, synced};

/// Display rows of `content` as `(is_boxed_row, width)`, where a boxed row is
/// one whose text starts with a box-drawing character. The width counts the
/// row's decoration cells too, as the renderer paints them.
fn rows(content: &str) -> Vec<(bool, usize, String)> {
    let (buf, doc) = synced(content, 0, false);
    let (lines, _snap) = emit(buf.content(), doc.blocks(), 80);
    let wrap = WrapMap::new(80).sync(buf.content(), &lines);
    let display = DisplaySnapshot::from_wrap(&wrap).expand_tables(&wrap, content);
    display
        .rows()
        .iter()
        .map(|r| {
            let text: String = r.spans.iter().map(|s| s.text(buf.content())).collect();
            let decor = r.decor.as_ref().map_or(0, |d| d.cells);
            let boxed = text.trim_start().starts_with(['┌', '│', '├', '└']);
            (boxed, decor + display_width(&text), text)
        })
        .collect()
}

fn assert_box_is_rectangular(content: &str) {
    let rows = rows(content);
    let boxed: Vec<_> = rows.iter().filter(|(boxed, ..)| *boxed).collect();
    assert!(
        boxed.len() >= 3,
        "no box rendered for {content:?}: {rows:?}"
    );
    let first = boxed[0].1;
    assert!(
        boxed.iter().all(|(_, width, _)| *width == first),
        "ragged box for {content:?}: {rows:?}"
    );
    assert!(
        rows.iter().all(|(_, _, text)| !text.contains("-|")),
        "raw delimiter bytes leaked into the box for {content:?}: {rows:?}"
    );
}

#[test]
fn quoted_table_with_only_a_delimiter_row_is_rectangular() {
    assert_box_is_rectangular("> |---|---|\n> |---|---|\n\n");
}

#[test]
fn doubly_quoted_table_with_only_a_delimiter_row_is_rectangular() {
    assert_box_is_rectangular("> > |---|---|\n> > |---|---|\n\n");
}

#[test]
fn quoted_table_with_a_body_row_is_rectangular() {
    assert_box_is_rectangular("> | a | b |\n> |---|---|\n> | 1 | 2 |\n");
}

#[test]
fn listed_table_with_only_a_delimiter_row_is_rectangular() {
    assert_box_is_rectangular("- x\n\n  |---|---|\n  |---|---|\n\ntail\n");
}

#[test]
fn listed_table_with_body_rows_has_borders_indented_like_its_rows() {
    assert_box_is_rectangular(
        "- x\n\n  | a | b |\n  |---|---|\n  | 1 | 2 |\n  | 3 | 4 |\n\ntail\n",
    );
}

#[test]
fn table_in_a_nested_list_is_rectangular() {
    assert_box_is_rectangular("- x\n  - y\n\n    | a |\n    |---|\n    | 1 |\n\ntail\n");
}

#[test]
fn table_in_a_list_in_a_quote_with_only_a_delimiter_row_is_rectangular() {
    assert_box_is_rectangular("> - x\n>\n>   |---|---|\n>   |---|---|\n\ntail\n");
}

#[test]
fn quoted_delimiter_only_table_with_crlf_line_ends_is_rectangular() {
    assert_box_is_rectangular("> |---|---|\r\n> |---|---|\r\n\r\n");
}

#[test]
fn quoted_delimiter_only_table_without_a_trailing_newline_is_rectangular() {
    assert_box_is_rectangular("> |---|---|\n> |---|---|");
}

#[test]
fn quoted_delimiter_row_with_trailing_spaces_is_rectangular() {
    assert_box_is_rectangular("> |---|---|\n> |---|---|   \n\n");
}
