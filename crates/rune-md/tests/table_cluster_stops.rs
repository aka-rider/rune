//! Every cluster stop of a rendered table row names the syntax column that a
//! lone `wrap_to_syntax` at the same byte names, so converting a whole row's
//! boundaries in one pass can never place a caret differently than
//! converting them one at a time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod table_render_common;

use rune_core::coords::WrapPoint;
use rune_md::emit::emit;
use rune_syntax::wrap::WrapMap;
use table_render_common::synced;

fn assert_stops_match_single_conversions(content: &str, width: u16) {
    let (buf, doc) = synced(content, 0, false);
    let (lines, _snap) = emit(buf.content(), doc.blocks(), width);
    let wrap = WrapMap::new(width).sync(buf.content(), &lines);
    let mut stops_seen = 0;
    for row in 0..wrap.total_rows() {
        for stop in wrap.cluster_stops(buf.content(), row) {
            let alone = wrap.wrap_to_syntax(
                buf.content(),
                WrapPoint {
                    row,
                    col: stop.byte,
                },
            );
            assert_eq!(stop.syntax, alone, "row {row}, byte {}", stop.byte);
            stops_seen += 1;
        }
    }
    assert!(stops_seen > 20, "fixture must render a table: {stops_seen}");
}

#[test]
fn a_grid_row_with_alignment_padding_and_wide_chars_converts_like_single_boundaries() {
    assert_stops_match_single_conversions(
        "| Name | 数量 | Note |\n| :--- | ---: | :---: |\n| Alice | 30 | ok |\n| 日本語 | 7 | a\u{301}bc |\n",
        80,
    );
}

#[test]
fn a_wrapped_row_converts_like_single_boundaries() {
    assert_stops_match_single_conversions(
        "| a | b |\n| --- | --- |\n| alpha beta gamma delta epsilon zeta eta theta | iota kappa lambda mu nu xi omicron pi rho |\n",
        40,
    );
}

#[test]
fn a_pivoted_row_converts_like_single_boundaries() {
    assert_stops_match_single_conversions(
        "| one | two | three |\n| --- | --- | --- |\n| aaaaaaaaaaaaaaaaaaaa | bbbbbbbbbbbbbbbbbbbb | cccccccccccccccccccc |\n",
        20,
    );
}
