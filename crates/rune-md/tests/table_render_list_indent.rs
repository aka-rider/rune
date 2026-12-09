//! A table inside a list item sits at the item's indent. Every visual row
//! of it (the boxed rows, their wrapped continuations, the synthesised
//! borders and the pivoted records) must start at that same indent and
//! still fit the pane, else the continuation rows jump back to column 0 and
//! the box spills past the right edge.

mod table_render_common;

use rune_md::emit::emit_with;
use rune_md::icons::IconSet;
use rune_md::snapshot::DisplaySnapshot;
use rune_syntax::element::WrapState;
use rune_syntax::scope::MarkdownScope;
use rune_syntax::wrap::{WrapMap, WrapMode};
use table_render_common::{display_rows_at, display_width, synced};

const WIDTH: u16 = 40;

fn table_in_list_item(cells: &[&str]) -> String {
    let row = |cells: Vec<&str>| format!("  | {} |\n", cells.join(" | "));
    let header = (1..=cells.len())
        .map(|n| format!("h{n}"))
        .collect::<Vec<_>>();
    format!(
        "- item\n\n{}  | {} |\n{}",
        row(header.iter().map(String::as_str).collect()),
        vec!["---"; cells.len()].join(" | "),
        row(cells.to_vec()),
    )
}

fn rows_below_the_item(content: &str) -> Vec<String> {
    let (buf, doc) = synced(content, 0, false);
    display_rows_at(&buf, &doc, WIDTH)
        .into_iter()
        .skip(1)
        .filter(|r| !r.is_empty())
        .collect()
}

fn assert_indented_and_fitting(rows: &[String]) {
    assert!(rows.len() > 3, "{rows:#?}");
    for row in rows {
        assert!(
            row.starts_with("  "),
            "row lost the item's indent: {rows:#?}"
        );
        assert!(
            display_width(row) <= WIDTH as usize,
            "{row:?} overflows: {rows:#?}"
        );
    }
}

#[test]
fn a_wrapped_table_in_a_list_item_keeps_the_indent_on_every_row() {
    let long = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
    assert_indented_and_fitting(&rows_below_the_item(&table_in_list_item(&[long, long])));
}

#[test]
fn a_pivoted_table_in_a_list_item_keeps_the_indent_on_every_row() {
    let long = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu";
    let rows = rows_below_the_item(&table_in_list_item(&[
        "alphaalphaalphaalphaalpha",
        "bravobravobravobravobravo",
        "charliecharliecharliecharlie",
        long,
    ]));
    assert!(
        rows.iter().all(|r| !r.contains('│')),
        "fixture must pivot: {rows:#?}"
    );
    assert_indented_and_fitting(&rows);
    let label_indents: Vec<usize> = rows
        .iter()
        .filter(|r| r.trim_start().starts_with('h'))
        .map(|r| r.len() - r.trim_start().len())
        .collect();
    assert_eq!(label_indents.len(), 4, "{rows:#?}");
    let mut distinct = label_indents.clone();
    distinct.dedup();
    assert_eq!(distinct.len(), 1, "the labels do not line up: {rows:#?}");
}

#[test]
fn a_pivoted_table_in_a_list_item_draws_no_row_of_bare_indent() {
    let (buf, doc) = synced(
        &table_in_list_item(&["alphaalphaalphaalphaalpha", "bravobravobravobravobravo"]),
        0,
        false,
    );
    let rows = display_rows_at(&buf, &doc, WIDTH);
    assert!(
        rows.iter().all(|r| !r.contains('│')),
        "fixture must pivot: {rows:#?}"
    );
    assert!(
        rows.iter().all(|r| r.is_empty() || !r.trim().is_empty()),
        "a hidden header or separator line drew its indent: {rows:#?}"
    );
}

#[test]
fn an_unwrapped_table_in_a_list_item_keeps_the_indent_in_a_pane_narrower_than_it() {
    let content = table_in_list_item(&["a", "b"]);
    let (buf, doc) = synced(&content, 0, false);
    let narrow = 2;
    let wrap = WrapState {
        width: narrow,
        mode: WrapMode::Off,
    };
    let (lines, _snap) = emit_with(
        buf.content(),
        doc.blocks(),
        &wrap,
        &IconSet::unicode(),
        MarkdownScope::Text.into(),
    );
    let wrapped = WrapMap::with_mode(narrow, WrapMode::Off).sync(buf.content(), &lines);
    let display = DisplaySnapshot::from_wrap(&wrapped).expand_tables(&wrapped);
    let rows: Vec<String> = display
        .rows()
        .iter()
        .skip(1)
        .map(|r| r.spans.iter().map(|s| s.text(buf.content())).collect())
        .filter(|r: &String| !r.is_empty())
        .collect();
    assert!(rows.len() > 3, "{rows:#?}");
    for row in &rows {
        assert_eq!(
            row.len() - row.trim_start().len(),
            2,
            "{row:?} moved off the item's indent: {rows:#?}"
        );
    }
}
