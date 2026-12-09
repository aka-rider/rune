#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

//! With word wrap off, a frame shows the columns the viewport is scrolled to.
//! Whatever the scroll offset, those columns must look exactly as the same
//! columns of a viewport wide enough to show the whole line from column 0:
//! same glyphs, styles, caret, selection, code background and decor.

use std::path::Path;
use std::sync::Arc;

use ratatui::style::Modifier;
use rune_core::buffer::Buffer;
use rune_core::coords::VisualCol;
use rune_core::cursor::CursorSet;
use rune_syntax::wrap::WrapMode;
use rune_tui::app::App;
use rune_tui::keymap::{KeyCode, KeyInput, Mods};
use rune_tui::render::{self, Cell};
use rune_tui::runtime::{Effects, Msg};
use rune_vfs::Mem;

const WIDTH: u16 = 50;
const HEIGHT: u16 = 24;

fn unit() -> &'static str {
    "ab\u{4f60}\u{597d}c d\u{4e16}e "
}

fn fixture() -> String {
    let long = unit().repeat(170);
    format!(
        "# {long}\n\n- {long}\n\n> {long}\n\n{long}\n\n```rust\nlet s = \"{long}\";\n```\n\n> ```\n> {long}\n> ```\n\n> > ```\n> > {long}\n> > ```\n\nshort\n"
    )
}

fn app() -> App {
    let vfs = Arc::new(Mem::new());
    let launch = rune_tui::resolved::ResolvedPath::resolve(vfs.as_ref(), Path::new("/x/w.md"))
        .expect("the launch path resolves");
    let mut app = App::new(Buffer::new(fixture()), Some(launch), vfs, None);
    app.active_doc_mut().viewport.wrap_mode = WrapMode::Off;
    app
}

fn render_at(app: &mut App, width: u16, scroll_col: usize) -> Vec<Vec<Cell>> {
    app.active_doc_mut().viewport.set_size(width, HEIGHT);
    app.sync_view();
    app.active_doc_mut().viewport.scroll_col = VisualCol(scroll_col);
    let view = app.active_doc().view.clone().expect("a synced view");
    render::build_rows(app, render::RowSource::Shown, &view)
}

// What a terminal shows of `cells` in columns `from..from + width`: a wide
// glyph cut by the left edge leaves blanks in its style, and a cell starting
// at or past the right edge is not drawn.
fn shown(cells: &[Cell], from: usize, width: usize) -> Vec<Cell> {
    let mut col = 0usize;
    let mut out = Vec::new();
    for cell in cells {
        let cell_width = usize::from(cell.width);
        if col >= from + width {
            break;
        }
        if col >= from {
            out.push(cell.clone());
        } else if col + cell_width > from {
            for _ in from..col + cell_width {
                out.push(Cell {
                    text: " ".into(),
                    width: 1,
                    ..cell.clone()
                });
            }
        }
        col += cell_width;
    }
    out
}

fn line_end_col(app: &mut App) -> usize {
    let rows = render_at(app, u16::MAX, 0);
    rows.iter()
        .map(|row| {
            let text = row
                .iter()
                .rposition(|c| c.buf_offset.is_some())
                .map_or(0, |i| i + 1);
            row[..text]
                .iter()
                .map(|c| usize::from(c.width))
                .sum::<usize>()
        })
        .max()
        .unwrap()
}

fn assert_window_matches_whole_line(app: &mut App, scroll_col: usize) {
    let whole = render_at(app, 2 * WIDTH + u16::try_from(scroll_col).unwrap(), 0);
    let window = render_at(app, WIDTH, scroll_col);
    assert_eq!(whole.len(), window.len());
    for (i, (whole_row, window_row)) in whole.iter().zip(&window).enumerate() {
        assert_eq!(
            shown(window_row, 0, usize::from(WIDTH)),
            shown(whole_row, scroll_col, usize::from(WIDTH)),
            "row {i} at scroll column {scroll_col}"
        );
    }
}

fn scroll_cols(end: usize) -> Vec<usize> {
    let mut cols: Vec<usize> = (0..8).collect();
    cols.extend(820..850);
    cols.extend(1660..1690);
    cols.extend([end / 2, end - 1, end, end + 1]);
    cols
}

fn caret_is_drawn(rows: &[Vec<Cell>]) -> bool {
    rows.iter()
        .flatten()
        .any(|cell| cell.style.add_modifier.contains(Modifier::REVERSED))
}

#[test]
fn a_scrolled_window_shows_the_same_columns_as_the_whole_line_with_the_caret_anywhere() {
    let mut app = app();
    let end = line_end_col(&mut app);
    let len = app.active_doc().buffer().content().len();
    let content = app.active_doc().buffer().content().to_string();
    let caret_offsets =
        [0, 1, 1500, 3000, len / 2, len - 1, len].map(|at| content.floor_char_boundary(at));
    for offset in caret_offsets {
        app.active_doc_mut()
            .move_cursors_closing_undo_group(CursorSet::new(offset));
        assert!(
            caret_is_drawn(&render_at(&mut app, u16::MAX, 0)),
            "the caret at {offset} must be drawn, or this compares nothing"
        );
        for scroll_col in scroll_cols(end) {
            assert_window_matches_whole_line(&mut app, scroll_col);
        }
    }
}

#[test]
fn a_selection_across_the_window_edges_matches_the_whole_line() {
    let mut app = app();
    let end = line_end_col(&mut app);
    let len = app.active_doc().buffer().content().len();
    let content = app.active_doc().buffer().content().to_string();
    let (start, end_byte) = (
        content.floor_char_boundary(700),
        content.floor_char_boundary(len - 700),
    );
    app.active_doc_mut().select_range(start, end_byte);
    for scroll_col in scroll_cols(end) {
        assert_window_matches_whole_line(&mut app, scroll_col);
    }
}

fn press(app: &mut App, code: KeyCode, mods: Mods) {
    let mut effects = Effects::default();
    rune_tui::app::update(app, Msg::Key(KeyInput { code, mods }), &mut effects);
    app.sync_view();
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c), Mods::NONE);
    }
}

fn previewing(find: &str, replace: &str) -> App {
    preview_in(app(), find, replace)
}

fn preview_in(mut app: App, find: &str, replace: &str) -> App {
    let ctrl = Mods {
        ctrl: true,
        ..Mods::NONE
    };
    press(&mut app, KeyCode::Char('f'), ctrl);
    type_text(&mut app, find);
    press(&mut app, KeyCode::Char('r'), ctrl);
    type_text(&mut app, replace);
    app
}

#[test]
fn a_replacement_previewed_wider_narrower_or_blank_shows_the_same_columns_as_the_whole_line() {
    for (find, replace, shown_text) in [
        (
            "c d",
            "\u{4e16}\u{4e16}\u{4e16}",
            "\u{4e16}\u{4e16}\u{4e16}",
        ),
        ("\u{597d}c", "z", "z"),
        ("d\u{4e16}", "", "   "),
    ] {
        let mut app = previewing(find, replace);
        let end = line_end_col(&mut app);
        let whole: String = render_at(&mut app, u16::MAX, 0)
            .iter()
            .flatten()
            .map(|cell| cell.text.as_str())
            .collect();
        assert!(
            whole.matches(shown_text).count() > 1_000,
            "{find:?} must preview as {shown_text:?} along every long line, or this compares nothing"
        );
        for scroll_col in scroll_cols(end) {
            assert_window_matches_whole_line(&mut app, scroll_col);
        }
    }
}

fn assert_scrolled_window_matches_whole_line(app: &mut App, scroll_col: usize) {
    let window = render_at(app, WIDTH, scroll_col);
    let whole = render_at(app, 2 * WIDTH + u16::try_from(scroll_col).unwrap(), 0);
    for (i, (whole_row, window_row)) in whole.iter().zip(&window).enumerate() {
        assert_eq!(
            shown(window_row, 0, usize::from(WIDTH)),
            shown(whole_row, scroll_col, usize::from(WIDTH)),
            "row {i} at scroll column {scroll_col}"
        );
    }
}

const FAR_ALONG: usize = 1_675;

#[test]
fn typing_more_of_the_replacement_moves_the_scrolled_preview_like_the_whole_line() {
    let mut app = previewing("c d", "z");
    render_at(&mut app, WIDTH, FAR_ALONG);

    type_text(&mut app, "zzz");

    assert_scrolled_window_matches_whole_line(&mut app, FAR_ALONG);
}

#[test]
fn toggling_regex_moves_the_scrolled_preview_like_the_whole_line() {
    let mut app = previewing("c d", "$0$0");
    render_at(&mut app, WIDTH, FAR_ALONG);

    press(&mut app, KeyCode::Char('r'), ALT);

    assert_scrolled_window_matches_whole_line(&mut app, FAR_ALONG);
    let whole: String = render_at(&mut app, u16::MAX, 0)
        .iter()
        .flatten()
        .map(|cell| cell.text.as_str())
        .collect();
    assert!(
        whole.contains("c dc d"),
        "the regex toggle must expand `$0`, or this compares nothing"
    );
}

const ALT: Mods = Mods {
    alt: true,
    ..Mods::NONE
};

#[test]
fn resizing_a_wrapped_pane_under_a_preview_draws_what_a_fresh_frame_would() {
    let soft_at = |width: u16| {
        let mut app = app();
        app.active_doc_mut().viewport.wrap_mode = WrapMode::Soft;
        app.active_doc_mut().viewport.set_size(width, HEIGHT);
        preview_in(app, "c d", "zzzzzz")
    };
    let mut app = soft_at(WIDTH);

    let resized = render_at(&mut app, WIDTH + 7, 0);

    assert_eq!(resized, render_at(&mut soft_at(WIDTH + 7), WIDTH + 7, 0));
}
