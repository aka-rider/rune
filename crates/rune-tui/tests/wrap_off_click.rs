#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

//! With word wrap off, a click far along a long line puts the caret on the
//! character drawn under the pointer, whatever the scroll offset.

use std::path::Path;
use std::sync::Arc;

use rune_core::buffer::Buffer;
use rune_core::coords::VisualCol;
use rune_syntax::wrap::WrapMode;
use rune_tui::app::{self, App, FrameSize};
use rune_tui::layout;
use rune_tui::pointer::{MouseButton, MouseInput, MouseKind};
use rune_tui::render::{self, Cell};
use rune_tui::runtime::{Effects, Msg};
use rune_vfs::Mem;

const WIDTH: u16 = 50;
const HEIGHT: u16 = 24;
const SCROLL_COLS: [usize; 3] = [0, 1_337, 2_180];

fn fixture() -> String {
    let long = "ab\u{4f60}\u{597d}c d\u{4e16}e ".repeat(170);
    format!("# {long}\n\n- {long}\n\n> {long}\n\n{long}\n\nshort\n")
}

fn app() -> App {
    let vfs = Arc::new(Mem::new());
    let launch = rune_tui::resolved::ResolvedPath::resolve(vfs.as_ref(), Path::new("/x/w.md"))
        .expect("the launch path resolves");
    let mut app = App::new(Buffer::new(fixture()), Some(launch), vfs, None);
    app.active_doc_mut().viewport.wrap_mode = WrapMode::Off;
    app.frame = Some(FrameSize::new(WIDTH, HEIGHT));
    app.sync_view();
    app
}

fn frame_at(app: &mut App, scroll_col: usize) -> Vec<Vec<Cell>> {
    app.active_doc_mut().viewport.scroll_col = VisualCol(scroll_col);
    let view = app.active_doc().view.clone().expect("a synced view");
    render::build_rows(app, render::RowSource::Shown, &view)
}

fn offset_drawn_at(row: &[Cell], column: usize) -> Option<u32> {
    let mut at = 0usize;
    for cell in row {
        let width = usize::from(cell.width);
        if column < at + width {
            return cell.buf_offset;
        }
        at += width;
    }
    None
}

fn click(app: &mut App, column: u16, row: u16) -> usize {
    app.pointer.end_click_run();
    let mut effects = Effects::default();
    app::update(
        app,
        Msg::Mouse(MouseInput {
            kind: MouseKind::Down(MouseButton::Left),
            column,
            row,
            shift: false,
            alt: false,
            ctrl: false,
        }),
        &mut effects,
    );
    app.active_doc().cursors().primary().position.get()
}

#[test]
fn a_click_far_along_a_long_unwrapped_line_lands_on_the_character_drawn_under_it() {
    let mut app = app();
    let editor = layout::geometry(app.frame_area(), &app).editor;
    let mut checked = 0;
    for scroll_col in SCROLL_COLS {
        let frame = frame_at(&mut app, scroll_col);
        for (r, row) in frame.iter().enumerate() {
            for c in 0..usize::from(editor.width) {
                let Some(drawn) = offset_drawn_at(row, c) else {
                    continue;
                };
                let (column, row_y) = (editor.x + c as u16, editor.y + r as u16);
                app.active_doc_mut().viewport.scroll_col = VisualCol(scroll_col);
                let landed = click(&mut app, column, row_y);
                assert_eq!(
                    landed, drawn as usize,
                    "scroll {scroll_col}, row {r}, column {c}"
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 500, "only {checked} cells were clicked");
}
