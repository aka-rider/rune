#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::Path;
use std::sync::Arc;

use rune_core::buffer::{AppliedEdit, Buffer};
use rune_core::cursor::CursorSet;
use rune_core::undo::{EditKind, Step};
use rune_tui::app::{self, App};
use rune_tui::commands::edit;
use rune_tui::keymap::{KeyCode, KeyInput, Mods};
use rune_tui::merge::MergeState;
use rune_tui::runtime::{Effects, Msg};
use rune_vfs::Mem;

const CTRL: Mods = Mods {
    ctrl: true,
    ..Mods::NONE
};
const ALT: Mods = Mods {
    alt: true,
    ..Mods::NONE
};
const SHIFT: Mods = Mods {
    shift: true,
    ..Mods::NONE
};
const SUP: Mods = Mods {
    sup: true,
    ..Mods::NONE
};
const ALT_SUP: Mods = Mods {
    alt: true,
    sup: true,
    ..Mods::NONE
};

fn app_with(content: &str) -> App {
    let mut app = App::new(Buffer::new(content), None, Arc::new(Mem::new()), None);
    let id = app.active;
    app.doc_mut(id)
        .unwrap()
        .move_cursors_closing_undo_group(CursorSet::new(content.len()));
    app.doc_mut(id).unwrap().viewport.set_size(80, 23);
    app
}

fn send(app: &mut App, msg: Msg) {
    let mut effects = Effects::default();
    app::update(app, msg, &mut effects);
    app.sync_view();
}

fn press(app: &mut App, code: KeyCode, mods: Mods) {
    send(app, Msg::Key(KeyInput { code, mods }));
}

fn type_str(app: &mut App, s: &str) {
    for c in s.chars() {
        press(app, KeyCode::Char(c), Mods::NONE);
    }
}

fn press_n(app: &mut App, n: usize, code: KeyCode, mods: Mods) {
    for _ in 0..n {
        press(app, code, mods);
    }
}

fn undo(app: &mut App) {
    press(app, KeyCode::Char('z'), CTRL);
}

fn redo(app: &mut App) {
    press(app, KeyCode::Char('y'), CTRL);
}

fn content(app: &App) -> String {
    app.active_doc().buffer().content().to_string()
}

fn caret(app: &App) -> usize {
    app.active_doc().cursors().primary().position.get()
}

fn pos(app: &App) -> usize {
    app.active_doc().journal.pos()
}

fn assert_undo_sequence(app: &mut App, expected: &[&str]) {
    for want in expected {
        undo(app);
        assert_eq!(content(app), *want);
    }
}

#[test]
fn typing_a_word_then_a_space_and_a_word_undoes_the_second_word_with_its_space() {
    let mut app = app_with("");
    type_str(&mut app, "foo bar");
    assert_undo_sequence(&mut app, &["foo", ""]);
}

#[test]
fn two_spaces_split_the_space_run_from_both_words() {
    let mut app = app_with("");
    type_str(&mut app, "foo  bar");
    assert_undo_sequence(&mut app, &["foo  ", "foo", ""]);
}

#[test]
fn enter_starts_a_group_that_absorbs_the_next_line() {
    let mut app = app_with("");
    type_str(&mut app, "abc");
    press(&mut app, KeyCode::Enter, Mods::NONE);
    type_str(&mut app, "def");
    assert_eq!(content(&app), "abc\ndef");
    assert_undo_sequence(&mut app, &["abc", ""]);
}

#[test]
fn a_backspace_run_is_restored_by_one_undo() {
    let mut app = app_with("hello world");
    press_n(&mut app, 5, KeyCode::Backspace, Mods::NONE);
    assert_eq!(content(&app), "hello ");
    assert_undo_sequence(&mut app, &["hello world"]);
}

#[test]
fn switching_backspace_to_typing_splits_groups() {
    let mut app = app_with("hello world");
    press_n(&mut app, 2, KeyCode::Backspace, Mods::NONE);
    type_str(&mut app, "xy");
    assert_eq!(content(&app), "hello worxy");
    assert_undo_sequence(&mut app, &["hello wor", "hello world"]);
}

#[test]
fn moving_the_cursor_between_typing_splits_groups() {
    let mut app = app_with("");
    type_str(&mut app, "abc");
    press(&mut app, KeyCode::Home, Mods::NONE);
    type_str(&mut app, "XY");
    assert_eq!(content(&app), "XYabc");
    assert_undo_sequence(&mut app, &["abc", ""]);
}

#[test]
fn paste_and_cut_are_each_one_group() {
    let mut app = app_with("");
    send(&mut app, Msg::Paste("AAA".to_string()));
    send(&mut app, Msg::Paste("BBB".to_string()));
    assert_undo_sequence(&mut app, &["AAA", ""]);

    let mut app = app_with("");
    type_str(&mut app, "foo bar");
    press_n(&mut app, 3, KeyCode::Left, SHIFT);
    press(&mut app, KeyCode::Char('x'), CTRL);
    assert_eq!(content(&app), "foo ");
    type_str(&mut app, "z");
    assert_undo_sequence(&mut app, &["foo ", "foo bar", "foo"]);
}

#[test]
fn word_delete_is_one_group() {
    let mut app = app_with("");
    type_str(&mut app, "foo bar baz");
    press(&mut app, KeyCode::Backspace, ALT);
    press(&mut app, KeyCode::Backspace, ALT);
    assert_eq!(content(&app), "foo ");
    assert_undo_sequence(&mut app, &["foo bar ", "foo bar baz"]);
}

#[test]
fn multi_cursor_typing_groups_like_single_cursor() {
    let mut app = app_with("x\nx");
    let id = app.active;
    app.doc_mut(id)
        .unwrap()
        .move_cursors_closing_undo_group(CursorSet::new(0));
    press(&mut app, KeyCode::Down, ALT_SUP);
    assert_eq!(app.active_doc().cursors().all().len(), 2);
    type_str(&mut app, "foo bar");
    assert_eq!(content(&app), "foo barx\nfoo barx");
    assert_undo_sequence(&mut app, &["foox\nfoox", "x\nx"]);
}

#[test]
fn every_press_over_a_long_mixed_history_removes_exactly_one_group() {
    let mut app = app_with("");
    type_str(&mut app, "one two");
    press(&mut app, KeyCode::Enter, Mods::NONE);
    send(&mut app, Msg::Paste("PQ".to_string()));
    press_n(&mut app, 2, KeyCode::Backspace, Mods::NONE);
    type_str(&mut app, "x");
    press(&mut app, KeyCode::Backspace, ALT);
    assert_eq!(content(&app), "one two\n");

    assert_undo_sequence(
        &mut app,
        &[
            "one two\nx",
            "one two\n",
            "one two\nPQ",
            "one two\n",
            "one two",
            "one",
            "",
        ],
    );
    undo(&mut app);
    assert_eq!(
        rune_tui::messages::newest_text(&app),
        Some("nothing to undo")
    );
}

#[test]
fn undo_restores_the_cursor_from_before_the_group() {
    let mut app = app_with("hello");
    press_n(&mut app, 2, KeyCode::Left, Mods::NONE);
    type_str(&mut app, "XY");
    assert_eq!(content(&app), "helXYlo");
    press(&mut app, KeyCode::Home, Mods::NONE);
    undo(&mut app);
    assert_eq!(content(&app), "hello");
    assert_eq!(caret(&app), 3);
}

#[test]
fn redo_restores_the_cursor_after_it() {
    let mut app = app_with("hello");
    press_n(&mut app, 2, KeyCode::Left, Mods::NONE);
    type_str(&mut app, "XY");
    undo(&mut app);
    assert_eq!(caret(&app), 3);
    redo(&mut app);
    assert_eq!(content(&app), "helXYlo");
    assert_eq!(caret(&app), 5);
}

#[test]
fn n_undos_then_n_redos_restore_the_buffer_byte_for_byte() {
    let mut app = app_with("");
    type_str(&mut app, "hi  there");
    press(&mut app, KeyCode::Enter, Mods::NONE);
    type_str(&mut app, "next line");
    press_n(&mut app, 3, KeyCode::Backspace, Mods::NONE);
    let original = content(&app);

    let mut seen = vec![original.clone()];
    while pos(&app) > 0 {
        undo(&mut app);
        seen.push(content(&app));
    }
    assert_eq!(seen.last().unwrap(), "");
    assert!(seen.len() > 3, "the fixture must span several groups");

    for want in seen.iter().rev().skip(1) {
        redo(&mut app);
        assert_eq!(content(&app), *want);
    }
    assert_eq!(content(&app), original);
}

#[test]
fn undo_on_an_empty_journal_changes_nothing() {
    let mut app = app_with("");
    undo(&mut app);
    assert_eq!(content(&app), "");
    assert_eq!(pos(&app), 0);
    assert_eq!(
        rune_tui::messages::newest_text(&app),
        Some("nothing to undo")
    );
    redo(&mut app);
    assert_eq!(
        rune_tui::messages::newest_text(&app),
        Some("nothing to redo")
    );
}

fn activate_merge(app: &mut App) {
    let id = app.active;
    app.merge = MergeState::Active {
        doc: id,
        session: rune_tui::merge::MergeSession {
            conflicts: Vec::new(),
            cur: 0,
            saved_display_name: None,
            theirs_obs: rune_db::ObsId::new(1).expect("nonzero"),
            theirs_text: String::new(),
            install_pos: 0,
        },
    };
}

#[test]
fn merge_active_consumes_exactly_one_step_per_press() {
    let mut app = app_with("");
    type_str(&mut app, "hello");
    let id = app.active;
    assert_eq!(app.doc(id).unwrap().journal.undo_group_len(), 5);

    activate_merge(&mut app);

    edit::undo(&mut app, id);
    assert_eq!(pos(&app), 4);
    edit::undo(&mut app, id);
    assert_eq!(pos(&app), 3);
}

#[test]
fn undo_from_the_middle_of_a_group_lands_on_its_start_and_redo_on_its_end() {
    let mut app = app_with("");
    type_str(&mut app, "hello");
    let id = app.active;
    activate_merge(&mut app);
    edit::undo(&mut app, id);
    assert_eq!((content(&app).as_str(), pos(&app)), ("hell", 4));
    press(&mut app, KeyCode::Char('m'), CTRL);
    assert!(
        matches!(app.merge, MergeState::Inactive),
        "^M closes the merge"
    );

    undo(&mut app);
    assert_eq!((content(&app).as_str(), pos(&app)), ("", 0));
    redo(&mut app);
    assert_eq!((content(&app).as_str(), pos(&app)), ("hello", 5));
}

#[test]
fn a_mid_run_apply_failure_stops_the_journal_at_the_step_actually_reached() {
    let mut app = app_with("abZ9");
    let id = app.active;

    let caret_at = |offset: usize| CursorSet::new(offset).all().to_vec();
    let insert = |start: usize, end: usize, text: &str| Step {
        edits: vec![AppliedEdit {
            start,
            end,
            deleted: String::new(),
            insert: text.to_string(),
        }],
        cursors_before: caret_at(start),
        cursors_after: caret_at(end),
        kind: EditKind::Insert,
        seals_before: false,
    };
    {
        let doc = app.doc_mut(id).unwrap();
        let mut unreachable_edit = insert(100, 100, "Q");
        unreachable_edit.cursors_after = caret_at(2);
        doc.journal.push(unreachable_edit);
        doc.journal.push(insert(2, 3, "Z"));
        doc.journal.push(insert(3, 4, "9"));
    }
    assert_eq!(
        app.doc(id).unwrap().journal.undo_group_len(),
        3,
        "the fixture must be one group so a single press walks into the bad step"
    );

    undo(&mut app);
    assert_eq!(
        content(&app),
        "ab",
        "the successful steps of this press must still have landed"
    );
    assert_eq!(
        pos(&app),
        1,
        "the journal position must sit at \
         the step actually reached, not the full planned count and not the \
         pre-press position"
    );
    assert!(
        rune_tui::messages::newest_text(&app)
            .unwrap_or_default()
            .starts_with("undo failed"),
        "the failed step must surface an error"
    );
}

#[test]
fn typing_after_a_vertical_move_is_one_group() {
    let mut app = app_with("first line\nsecond line");
    type_str(&mut app, "X");
    let after_x = content(&app);
    press(&mut app, KeyCode::Up, Mods::NONE);
    type_str(&mut app, "abc");
    assert_undo_sequence(&mut app, &[&after_x, "first line\nsecond line"]);
}

#[test]
fn typing_after_an_undo_starts_a_new_group() {
    let mut app = app_with("");
    type_str(&mut app, "foo bar");
    undo(&mut app);
    type_str(&mut app, "x");
    assert_eq!(content(&app), "foox");
    assert_undo_sequence(&mut app, &["foo", ""]);
}

#[test]
fn a_cursor_move_that_returns_to_the_same_spot_still_splits_groups() {
    let mut app = app_with("");
    type_str(&mut app, "ab");
    press(&mut app, KeyCode::Enter, Mods::NONE);
    let at_line_start = app.active_doc().cursors().primary();
    press(&mut app, KeyCode::Left, Mods::NONE);
    press(&mut app, KeyCode::Right, Mods::NONE);
    assert_eq!(app.active_doc().cursors().primary(), at_line_start);
    type_str(&mut app, "c");
    assert_undo_sequence(&mut app, &["ab\n", "ab", ""]);
}

#[test]
fn saving_closes_the_group() {
    let vfs = Arc::new(Mem::new());
    let path = rune_tui::resolved::ResolvedPath::resolve(vfs.as_ref(), Path::new("/doc.md"))
        .expect("the launch path resolves");
    let mut app = App::new(Buffer::new(""), Some(path), vfs, None);
    app.active_doc_mut().viewport.set_size(80, 23);
    type_str(&mut app, "foo");
    press(&mut app, KeyCode::Char('s'), SUP);
    type_str(&mut app, "bar");
    assert_eq!(content(&app), "foobar");
    assert_undo_sequence(&mut app, &["foo", ""]);
}

#[test]
fn deleting_a_one_letter_word_is_its_own_group() {
    let mut app = app_with("");
    type_str(&mut app, "abc d");
    press(&mut app, KeyCode::Backspace, ALT);
    press(&mut app, KeyCode::Backspace, Mods::NONE);
    assert_eq!(content(&app), "abc");
    assert_undo_sequence(&mut app, &["abc ", "abc d"]);
}
