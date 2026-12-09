#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use rune_core::buffer::Buffer;
use rune_vfs::Mem;

use super::*;

fn app_with_messages_open() -> App {
    let mut app = App::new(Buffer::new("hello"), None, Arc::new(Mem::new()), None);
    app.frame = Some(crate::app::FrameSize::new(120, 34));
    info(&mut app, "seed a message so the pane has content");
    app
}

#[test]
fn a_click_with_a_vetoed_focus_transition_never_selects_text() {
    let mut app = app_with_messages_open();
    app.focus_title();
    app.title.set_text("bad/name");
    assert_eq!(app.focus(), Pane::Title, "test setup: title holds focus");
    app.sync_view();
    let area = app.frame_area();
    let rect = crate::layout::geometry(area, &app)
        .messages
        .expect("test setup: the messages pane must be painted this frame");

    let mut effects = Effects::default();
    mouse(
        &mut app,
        MouseInput {
            kind: MouseKind::Down(MouseButton::Left),
            column: rect.x,
            row: rect.y + 1,
            shift: false,
            alt: false,
            ctrl: false,
        },
        &mut effects,
    );

    assert_eq!(
        app.focus(),
        Pane::Title,
        "the invalid name must keep vetoing the transition"
    );
    assert!(
        app.pointer.drag().is_none(),
        "a click that never focused the pane must not latch a drag"
    );
    assert!(
        !app.messages.doc.cursors().primary().has_selection(),
        "a click that never focused the pane must not place a selection"
    );
}

#[test]
fn scrolling_before_the_log_view_is_synced_is_unclamped() {
    let mut app = App::new(Buffer::new(""), None, Arc::new(Mem::new()), None);
    assert!(
        app.messages.doc.view.is_none(),
        "test setup: the log view is never synced"
    );
    scroll(&mut app, 1_000_000);
    assert_eq!(
        app.messages.doc.viewport.scroll_row,
        DisplayRow(1_000_000),
        "with no known row count, a scroll must not be clamped to any ceiling"
    );
}
