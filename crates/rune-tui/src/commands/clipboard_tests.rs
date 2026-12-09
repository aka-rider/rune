#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;
use crate::commands::test_support::selecting;
use rune_core::buffer::Buffer;
use rune_core::cursor::CursorSet;
use rune_vfs::Mem;
use std::sync::Arc;

fn app_with(content: &str, cursor_offset: usize) -> App {
    let mut app = App::new(Buffer::new(content), None, Arc::new(Mem::new()), None);
    let id = app.active;
    app.doc_mut(id)
        .unwrap()
        .move_cursors_closing_undo_group(CursorSet::new(cursor_offset.min(content.len())));
    app.doc_mut(id).unwrap().viewport.set_size(80, 23);
    app
}

fn expected_osc52(text: &str) -> Vec<u8> {
    osc52_copy(text.as_bytes())
}

#[test]
fn copy_of_a_selection_emits_exactly_one_osc52_raw_chunk_with_the_selected_bytes() {
    let mut app = app_with("hello world", 0);
    let id = app.active;
    selecting(&mut app, id, 0, 5);
    let mut effects = Effects::default();
    copy(&mut app, id, &mut effects);

    assert_eq!(effects.raw_bytes(), vec![expected_osc52("hello")]);
    assert!(effects.cmds.is_empty(), "copy must never spawn a Cmd");
    assert_eq!(
        app.doc(id).unwrap().buffer().content(),
        "hello world",
        "copy must never mutate the buffer"
    );
}

#[test]
fn copy_with_no_selection_copies_the_whole_line_including_its_trailing_newline() {
    let mut app = app_with("first\nsecond\nthird", 8);
    let id = app.active;
    let mut effects = Effects::default();
    copy(&mut app, id, &mut effects);

    assert_eq!(effects.raw_bytes(), vec![expected_osc52("second\n")]);
}

#[test]
fn copy_with_no_selection_on_the_last_line_has_no_trailing_newline() {
    let mut app = app_with("first\nsecond\nthird", 15);
    let id = app.active;
    let mut effects = Effects::default();
    copy(&mut app, id, &mut effects);

    assert_eq!(effects.raw_bytes(), vec![expected_osc52("third")]);
}

#[test]
fn copy_of_a_reversed_selection_emits_exactly_the_highlighted_bytes() {
    let mut app = app_with("hello world", 5);
    let id = app.active;
    selecting(&mut app, id, 5, 0);
    let mut effects = Effects::default();
    copy(&mut app, id, &mut effects);

    assert_eq!(effects.raw_bytes(), vec![expected_osc52("hello")]);
}

#[test]
fn cut_removes_the_selection_journals_it_and_emits_the_same_osc52_payload() {
    let mut app = app_with("hello world", 0);
    let id = app.active;
    selecting(&mut app, id, 0, 5);
    let mut effects = Effects::default();
    cut(&mut app, id, &mut effects);

    assert_eq!(effects.raw_bytes(), vec![expected_osc52("hello")]);
    assert_eq!(app.doc(id).unwrap().buffer().content(), " world");
    assert_eq!(app.doc(id).unwrap().journal.len(), 1);

    edit::undo(&mut app, id);
    assert_eq!(
        app.doc(id).unwrap().buffer().content(),
        "hello world",
        "undo must restore what cut removed"
    );
}

#[test]
fn copy_over_the_osc52_cap_posts_a_message_instead_of_writing_raw() {
    let huge = "x".repeat(OSC52_MAX_PAYLOAD_BYTES + 1);
    let mut app = app_with(&huge, 0);
    let id = app.active;
    selecting(&mut app, id, 0, huge.len());
    let mut effects = Effects::default();
    copy(&mut app, id, &mut effects);

    assert!(
        effects.raw_bytes().is_empty(),
        "an over-cap selection must never reach the OSC 52 raw output"
    );
    assert!(
        crate::messages::newest_text(&app).is_some(),
        "an over-cap copy must post a message reporting the failure"
    );
}

#[test]
fn cut_over_the_osc52_cap_keeps_the_text_and_says_it_was_not_cut() {
    let huge = "x".repeat(OSC52_MAX_PAYLOAD_BYTES + 1);
    let mut app = app_with(&huge, 0);
    let id = app.active;
    selecting(&mut app, id, 0, huge.len());
    let mut effects = Effects::default();
    cut(&mut app, id, &mut effects);

    assert!(
        effects.raw_bytes().is_empty(),
        "an over-cap selection must never reach the OSC 52 raw output"
    );
    assert_eq!(
        crate::messages::newest_text(&app),
        Some("selection was not cut: it could not be copied to the clipboard")
    );
    assert_eq!(
        app.doc(id).unwrap().buffer().content(),
        &huge,
        "text that never reached the clipboard must not be deleted"
    );
}

#[test]
fn cut_with_no_selection_removes_the_whole_line_including_its_newline() {
    let mut app = app_with("first\nsecond\nthird", 8);
    let id = app.active;
    let mut effects = Effects::default();
    cut(&mut app, id, &mut effects);

    assert_eq!(effects.raw_bytes(), vec![expected_osc52("second\n")]);
    assert_eq!(app.doc(id).unwrap().buffer().content(), "first\nthird");
}

#[test]
fn cut_on_a_read_only_editor_copies_but_does_not_mutate_the_buffer() {
    let mut app = app_with("hello world", 0);
    let id = app.active;
    selecting(&mut app, id, 0, 5);
    app.doc_mut(id).unwrap().read_only = crate::document::ReadOnly::Always;
    let before_version = app.doc(id).unwrap().buffer().version();

    let mut effects = Effects::default();
    cut(&mut app, id, &mut effects);

    assert_eq!(effects.raw_bytes(), vec![expected_osc52("hello")]);
    assert_eq!(app.doc(id).unwrap().buffer().content(), "hello world");
    assert_eq!(app.doc(id).unwrap().buffer().version(), before_version);
    assert_eq!(app.doc(id).unwrap().journal.len(), 0);
    assert_eq!(
        messages::newest_text(&app),
        Some("copied, not cut: this document is read-only")
    );
}

#[test]
fn cut_on_a_read_only_editor_with_a_selection_too_large_for_the_clipboard_says_both_things() {
    let big = "x".repeat(OSC52_MAX_PAYLOAD_BYTES + 1);
    let mut app = app_with(&big, 0);
    let id = app.active;
    selecting(&mut app, id, 0, big.len());
    app.doc_mut(id).unwrap().read_only = crate::document::ReadOnly::Always;

    let mut effects = Effects::default();
    cut(&mut app, id, &mut effects);

    assert!(effects.raw_bytes().is_empty());
    let log = messages::log_text(&app);
    assert!(log.contains("too large to copy"), "log was {log:?}");
    assert!(
        log.contains("this document is read-only"),
        "log was {log:?}"
    );
    assert!(!log.contains("copied, not cut"), "log was {log:?}");
}

#[test]
fn paste_spawns_exactly_one_pbpaste_cmd_and_never_touches_the_buffer_or_raw() {
    let app = app_with("ac", 1);
    let mut effects = Effects::default();
    paste(&mut effects, PasteTarget::Document(app.active));

    assert_eq!(effects.cmds.len(), 1);
    assert!(
        effects.raw_bytes().is_empty(),
        "paste must never emit raw bytes"
    );
}

#[test]
fn handle_paste_content_inserts_at_the_caret_and_journals_it() {
    let mut app = app_with("ac", 1);
    let id = app.active;
    handle_paste_content(&mut app, id, "b");

    assert_eq!(app.doc(id).unwrap().buffer().content(), "abc");
    assert_eq!(
        app.doc(id).unwrap().cursors().primary().position,
        rune_core::coords::BufferOffset(2)
    );
    assert_eq!(app.doc(id).unwrap().journal.len(), 1);
}

#[test]
fn bracketed_paste_and_clipboard_read_funnel_through_the_same_insertion_path() {
    use crate::app;
    use crate::runtime::Msg;

    let mut paste_app = app_with("ac", 1);
    let paste_id = paste_app.active;
    let mut effects = Effects::default();
    app::update(&mut paste_app, Msg::Paste("b".to_string()), &mut effects);

    let mut read_app = app_with("ac", 1);
    let read_id = read_app.active;
    let mut effects2 = Effects::default();
    app::update(
        &mut read_app,
        Msg::ClipboardRead {
            text: "b".to_string(),
            target: PasteTarget::Document(read_id),
        },
        &mut effects2,
    );

    assert_eq!(paste_app.doc(paste_id).unwrap().buffer().content(), "abc");
    assert_eq!(
        paste_app.doc(paste_id).unwrap().buffer().content(),
        read_app.doc(read_id).unwrap().buffer().content(),
        "Msg::Paste and Msg::ClipboardRead must produce identical results"
    );
    assert_eq!(
        paste_app
            .doc(paste_id)
            .unwrap()
            .cursors()
            .primary()
            .position,
        read_app.doc(read_id).unwrap().cursors().primary().position
    );
    assert_eq!(
        paste_app.doc(paste_id).unwrap().journal.len(),
        read_app.doc(read_id).unwrap().journal.len()
    );
}

#[test]
fn bracketed_paste_while_the_find_panel_is_focused_lands_in_the_draft() {
    use crate::app;
    use crate::runtime::Msg;

    let mut app = app_with("ac", 1);
    crate::find::open(
        &mut app,
        crate::find::FilterKind::ThisFile,
        false,
        &mut crate::runtime::Effects::default(),
    );
    let id = app.active;
    let before = app.doc(id).unwrap().buffer().content().to_string();

    let mut effects = Effects::default();
    app::update(&mut app, Msg::Paste("b".to_string()), &mut effects);

    assert_eq!(
        app.doc(id).unwrap().buffer().content(),
        before,
        "the document buffer must be untouched while the panel is focused"
    );
    assert_eq!(app.find_draft(), Some("b"));
}

#[test]
fn handle_paste_content_is_a_no_op_on_a_read_only_editor() {
    let mut app = app_with("ac", 1);
    let id = app.active;
    app.doc_mut(id).unwrap().read_only = crate::document::ReadOnly::Always;
    handle_paste_content(&mut app, id, "b");

    assert_eq!(app.doc(id).unwrap().buffer().content(), "ac");
    assert_eq!(app.doc(id).unwrap().journal.len(), 0);
}

#[test]
fn bracketed_paste_while_a_non_editor_pane_is_focused_refuses_with_feedback() {
    use crate::app;
    use crate::runtime::Msg;

    for pane in [Pane::Explorer, Pane::Tabs, Pane::Messages] {
        let mut app = app_with("ac", 1);
        app.frame = Some(crate::app::FrameSize::new(120, 34));
        app.splits.left.show();
        if pane == Pane::Messages {
            crate::messages::toggle(&mut app, &mut Effects::default());
        }
        assert_eq!(
            app.set_focus_pane(pane, &mut Effects::default()),
            crate::focus::FocusChange::Moved
        );
        assert_eq!(app.focus(), pane, "test setup: {pane:?} must be focusable");

        let mut effects = Effects::default();
        app::update(&mut app, Msg::Paste("b".to_string()), &mut effects);

        assert_eq!(
            app.doc(app.active).unwrap().buffer().content(),
            "ac",
            "{pane:?} focused must never let bracketed paste reach the editor's document"
        );
        assert_eq!(
            crate::messages::newest_text(&app),
            Some("nothing to paste into here"),
            "{pane:?} focused must refuse the paste with feedback"
        );
    }
}

#[test]
fn handle_paste_content_of_empty_text_is_a_no_op() {
    let mut app = app_with("ac", 1);
    let id = app.active;
    handle_paste_content(&mut app, id, "");

    assert_eq!(app.doc(id).unwrap().buffer().content(), "ac");
    assert_eq!(app.doc(id).unwrap().journal.len(), 0);
}

#[test]
fn copy_with_nothing_to_copy_says_so() {
    let mut app = app_with("", 0);
    let id = app.active;
    let mut effects = Effects::default();
    copy(&mut app, id, &mut effects);

    assert!(effects.raw_bytes().is_empty());
    assert_eq!(messages::newest_text(&app), Some(NOTHING_TO_COPY));
}

#[test]
fn cut_with_nothing_to_copy_says_so_and_changes_nothing() {
    let mut app = app_with("", 0);
    let id = app.active;
    let mut effects = Effects::default();
    cut(&mut app, id, &mut effects);

    assert_eq!(messages::newest_text(&app), Some(NOTHING_TO_COPY));
    assert_eq!(app.doc(id).unwrap().journal.len(), 0);
}

#[test]
fn a_selection_the_buffer_cannot_slice_is_refused_not_copied_as_empty() {
    use rune_core::coords::{BufferOffset, VisualCol};
    use rune_core::cursor::{Cursor, CursorId};

    let buf = Buffer::new("abc");
    let beyond_the_end = CursorSet::new_from(&[Cursor {
        position: BufferOffset(100),
        anchor: BufferOffset(1),
        desired_col: VisualCol(0),
        id: CursorId::FIRST,
    }]);

    assert!(extract_copy_text(&buf, &beyond_the_end).is_err());
    assert_eq!(
        extract_copy_text(&buf, &CursorSet::new(1)).as_deref(),
        Ok("abc")
    );
}
