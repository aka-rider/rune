//! Vertical motion through the real update seam: every Up/Down/PageUp/
//! PageDown either moves a caret to another visual row or gives visible
//! feedback (the title takes focus, or a message says the document ends).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod tui_edit_common;

use rune_core::coords::{BufferOffset, VisualCol};
use rune_core::cursor::{Cursor, CursorId, CursorSet};
use rune_tui::app::App;
use rune_tui::document::ReadOnly;
use rune_tui::focus::{self, FocusTarget};
use rune_tui::keymap::{KeyCode, Mods};
use rune_tui::messages;

use tui_edit_common::{SHIFT, app_for, press};

const NARROW: u16 = 12;
const WRAPPED_FIRST_LINE: &str = "alpha beta gamma delta epsilon\nnext\n";

fn app_at(content: &str, caret: usize, width: u16) -> App {
    let mut app = app_for(content, caret);
    app.active_doc_mut()
        .viewport
        .set_size(width, tui_edit_common::HEIGHT - 1);
    app.sync_view();
    app
}

fn caret(app: &App) -> usize {
    app.active_doc().cursors().primary().position.get()
}

fn positions(app: &App) -> Vec<usize> {
    app.active_doc()
        .cursors()
        .all()
        .iter()
        .map(|c| c.position.get())
        .collect()
}

#[test]
fn up_on_the_second_row_of_a_wrapped_first_line_moves_to_its_first_row() {
    let second_row = WRAPPED_FIRST_LINE.find("gamma").unwrap();
    let mut app = app_at(WRAPPED_FIRST_LINE, second_row, NARROW);

    press(&mut app, KeyCode::Up, Mods::NONE);

    assert_eq!(focus::target(&app), FocusTarget::Editor);
    assert!(
        caret(&app) < second_row,
        "Up must reach the first row of the line, caret stayed at {}",
        caret(&app)
    );
}

#[test]
fn up_on_the_first_row_hands_focus_to_the_title() {
    let mut app = app_at(WRAPPED_FIRST_LINE, 3, NARROW);

    press(&mut app, KeyCode::Up, Mods::NONE);

    assert_eq!(focus::target(&app), FocusTarget::Title);
}

#[test]
fn down_at_the_end_of_the_document_says_so() {
    let content = "one\ntwo";
    let mut app = app_at(content, content.len(), 80);

    press(&mut app, KeyCode::Down, Mods::NONE);

    assert_eq!(caret(&app), content.len());
    assert_eq!(messages::newest_text(&app), Some("End of document"));
}

#[test]
fn down_on_the_last_row_moves_to_the_end_before_it_says_so() {
    let content = "one\ntwo";
    let mut app = app_at(content, 5, 80);

    press(&mut app, KeyCode::Down, Mods::NONE);

    assert_eq!(caret(&app), content.len());
    assert_eq!(messages::newest_text(&app), None);
}

#[test]
fn shift_up_at_the_start_of_the_document_says_so() {
    let mut app = app_at("one\ntwo", 0, 80);

    press(&mut app, KeyCode::Up, SHIFT);

    assert_eq!(caret(&app), 0);
    assert_eq!(messages::newest_text(&app), Some("Start of document"));
}

#[test]
fn page_down_at_the_end_of_the_document_says_so() {
    let content = "one\ntwo";
    let mut app = app_at(content, content.len(), 80);

    press(&mut app, KeyCode::PageDown, Mods::NONE);

    assert_eq!(messages::newest_text(&app), Some("End of document"));
}

#[test]
fn up_moves_the_cursor_below_even_when_another_sits_on_the_first_row() {
    let content = "one\ntwo\nthree\n";
    let three = content.find("three").unwrap();
    let mut app = app_at(content, 0, 80);
    app.active_doc_mut()
        .move_cursors_closing_undo_group(CursorSet::new_from_positions(&[1, three]));
    app.sync_view();

    press(&mut app, KeyCode::Up, Mods::NONE);

    assert!(
        positions(&app).iter().any(|&p| (4..8).contains(&p)),
        "the cursor on `three` must reach `two`, cursors at {:?}",
        positions(&app)
    );
}

#[test]
fn down_into_a_rendered_table_lands_on_its_header_row_at_the_desired_column() {
    let content = "intro\n| Name | Notes |\n| --- | --- |\n| a | b |\n";
    let mut app = app_at(content, 0, 80);
    app.active_doc_mut()
        .move_cursors_closing_undo_group(CursorSet::new_from(&[Cursor {
            position: BufferOffset(2),
            anchor: BufferOffset(2),
            desired_col: VisualCol(2),
            id: CursorId::FIRST,
        }]));
    app.sync_view();

    press(&mut app, KeyCode::Down, Mods::NONE);

    assert_eq!(caret(&app), content.find("| Name").unwrap() + 2);
}

#[test]
fn up_from_below_a_wrapped_table_lands_on_the_last_row_of_its_last_line() {
    let last = "| b | a long cell that wraps |";
    let content = format!("| h | i |\n| --- | --- |\n{last}\nafter\n");
    let after = content.find("after").unwrap();
    let mut app = app_at(&content, after, NARROW);

    press(&mut app, KeyCode::Up, Mods::NONE);

    let last_start = content.find(last).unwrap();
    let landed = caret(&app);
    assert!(
        landed > last_start + NARROW as usize,
        "Up must land on the last visual row of the table's last line, landed at {landed}"
    );
    press(&mut app, KeyCode::Up, Mods::NONE);
    assert!(
        (last_start..landed).contains(&caret(&app)),
        "a second Up must stay on the same source line, one row higher, landed at {}",
        caret(&app)
    );
}

#[test]
fn up_leaves_a_cursor_on_the_first_row_in_place_while_another_moves() {
    let content = "one\ntwo\nthree\n";
    let three = content.find("three").unwrap();
    let mut app = app_at(content, 0, 80);
    app.active_doc_mut()
        .move_cursors_closing_undo_group(CursorSet::new_from_positions(&[1, three]));
    app.sync_view();

    press(&mut app, KeyCode::Up, Mods::NONE);

    assert_eq!(positions(&app), vec![1, content.find("two").unwrap()]);
    assert_eq!(focus::target(&app), FocusTarget::Editor);

    press(&mut app, KeyCode::Up, Mods::NONE);
    press(&mut app, KeyCode::Up, Mods::NONE);

    assert_eq!(positions(&app), vec![0, 1]);
    assert_eq!(focus::target(&app), FocusTarget::Title);
}

#[test]
fn page_down_over_a_tall_pivoted_table_moves_at_most_one_screen() {
    let url = format!("https://{}", "a".repeat(40));
    let records: String = (0..60)
        .map(|i| format!("| r{i} | quick brown fox | {url} |\n"))
        .collect();
    let content = format!("intro\n\n| Name | Notes | URL |\n| --- | --- | --- |\n{records}");
    let mut app = app_at(&content, 0, 20);
    let page = usize::from(app.active_doc().viewport.height) - 1;

    press(&mut app, KeyCode::PageDown, Mods::NONE);

    let line = app
        .active_doc()
        .buffer()
        .offset_to_line_col(caret(&app))
        .line;
    let first_record = 4;
    let records_per_page = page / 4 + 1;
    assert!(
        (first_record..=first_record + records_per_page).contains(&line),
        "PageDown over {page} display rows of 4-row pivoted records must land within \
         {records_per_page} records of the table's first, landed on line {line}"
    );
}

fn type_str(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c), Mods::NONE);
    }
}

#[test]
fn down_right_after_typing_keeps_the_column_the_typing_ended_at() {
    let content = "ab\nlonger line\n";
    let mut app = app_at(content, 2, 80);

    type_str(&mut app, "XYZ");
    press(&mut app, KeyCode::Down, Mods::NONE);

    assert_eq!(caret(&app), "abXYZ\n".len() + 5);
}

#[test]
fn down_right_after_typing_with_two_carets_keeps_each_ones_column() {
    let content = "ab\nlonger line\ncd\nlonger line\n";
    let second = content.find("cd").unwrap() + 2;
    let mut app = app_at(content, 0, 80);
    app.active_doc_mut()
        .move_cursors_closing_undo_group(CursorSet::new_from_positions(&[2, second]));
    app.sync_view();

    type_str(&mut app, "XYZ");
    press(&mut app, KeyCode::Down, Mods::NONE);

    let typed = "abXYZ\nlonger line\ncdXYZ\nlonger line\n";
    assert_eq!(
        positions(&app),
        vec![
            typed.find("longer line").unwrap() + 5,
            typed.rfind("longer line").unwrap() + 5
        ]
    );
}

#[test]
fn up_right_after_typing_on_a_wrapped_row_keeps_the_column_on_the_row_above() {
    let second_row = WRAPPED_FIRST_LINE.find("gamma").unwrap();
    let mut app = app_at(WRAPPED_FIRST_LINE, second_row, NARROW);

    type_str(&mut app, "XY");
    press(&mut app, KeyCode::Up, Mods::NONE);

    assert_eq!(caret(&app), 2);
}

const ALT_SUP: Mods = Mods {
    shift: false,
    alt: true,
    ctrl: false,
    sup: true,
};

#[test]
fn add_cursor_above_on_the_first_line_says_so() {
    let mut app = app_at("one\ntwo", 1, 80);

    press(&mut app, KeyCode::Up, ALT_SUP);

    assert_eq!(positions(&app), vec![1]);
    assert_eq!(messages::newest_text(&app), Some("Start of document"));
}

#[test]
fn add_cursor_below_on_the_last_line_says_so() {
    let mut app = app_at("one\ntwo", 5, 80);

    press(&mut app, KeyCode::Down, ALT_SUP);

    assert_eq!(positions(&app), vec![5]);
    assert_eq!(messages::newest_text(&app), Some("End of document"));
}

#[test]
fn add_cursor_below_with_a_line_left_adds_a_cursor_without_a_message() {
    let mut app = app_at("one\ntwo", 0, 80);

    press(&mut app, KeyCode::Down, ALT_SUP);

    assert_eq!(positions(&app), vec![0, 4]);
    assert_eq!(messages::newest_text(&app), None);
}

#[test]
fn up_at_the_top_of_a_read_only_document_says_the_document_starts_there() {
    for read_only in [ReadOnly::Reading, ReadOnly::Always] {
        let mut app = app_at("one\ntwo", 0, 80);
        app.active_doc_mut().read_only = read_only;

        press(&mut app, KeyCode::Up, Mods::NONE);

        assert_eq!(
            messages::newest_text(&app),
            Some("Start of document"),
            "{read_only:?}"
        );
    }
}
