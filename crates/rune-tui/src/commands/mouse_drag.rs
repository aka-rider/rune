use crate::app::App;
use crate::commands::mouse::extend_drag_cursor;
use crate::commands::mouse_hit::hit_test;
use crate::commands::nav_scroll;
use crate::document::Document;
use crate::generation::DragHoldGen;
use crate::pointer::{Drag, EditorDrag, MouseInput};
use crate::runtime::{Msg, TimerKey, TimerMsgKey};
use ratatui::layout::Rect;
use rune_core::coords::DisplayRow;
use rune_syntax::wrap::WrapMode;

const DRAG_AUTOSCROLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);
const DRAG_AUTOSCROLL_ROWS: isize = 1;

pub(crate) fn begin_editor_drag(app: &mut App, anchor: usize) {
    app.pointer.begin_drag(Drag::Editor(EditorDrag {
        anchor,
        doc: app.active,
        buffer_version: app.active_doc().buffer().version(),
    }));
}

pub(crate) fn editor_drag_is_live(app: &App, drag: EditorDrag) -> bool {
    drag.doc == app.active && drag.buffer_version == app.active_doc().buffer().version()
}

pub(crate) fn end_text_drag(app: &mut App) {
    if matches!(
        app.pointer.drag(),
        Some(Drag::Editor(_) | Drag::Messages { .. })
    ) {
        end_drag(app);
    }
}

pub(crate) fn handle_left_drag(app: &mut App, anchor: usize, input: MouseInput) {
    let area = app.frame_area();
    let editor = crate::layout::geometry(area, app).editor;
    let beside_the_pane = (editor.y..editor.bottom()).contains(&input.row)
        && !(editor.x..editor.right()).contains(&input.column);
    let held_beside = beside_the_pane && app.active_doc().wrap_mode() == WrapMode::Off;
    let held_past = if input.row < editor.y {
        Some(-DRAG_AUTOSCROLL_ROWS)
    } else if input.row >= editor.bottom() {
        Some(DRAG_AUTOSCROLL_ROWS)
    } else {
        None
    };
    if !held_beside && held_past.is_none() {
        end_drag_autoscroll(app);
        if editor.contains(ratatui::layout::Position::new(input.column, input.row)) {
            extend_drag_to(
                app,
                anchor,
                pane_col(editor, input),
                input.row.saturating_sub(editor.y),
            );
        }
        return;
    }
    let before = drag_progress(app);
    let row = match held_past {
        Some(rows) => autoscroll_rows(app.active_doc_mut(), rows),
        None => input.row.saturating_sub(editor.y),
    };
    extend_drag_to(app, anchor, pane_col(editor, input), row);
    if drag_progress(app) == before {
        end_drag_autoscroll(app);
    } else {
        arm_autoscroll(app, input);
    }
}

fn autoscroll_rows(doc: &mut Document, rows: isize) -> u16 {
    let (scrolled_from, mode) = (doc.viewport.scroll_row, doc.viewport.mode);
    nav_scroll::scroll_lines(doc, rows);
    let height = usize::from(doc.viewport.height);
    let edge = if doc.viewport.scroll_row == scrolled_from {
        doc.viewport.mode = mode;
        0
    } else {
        doc.viewport.effective_scrolloff()
    };
    let row = if rows < 0 {
        edge
    } else {
        height.saturating_sub(1 + edge)
    };
    u16::try_from(row).unwrap_or(u16::MAX)
}

fn drag_progress(app: &App) -> (DisplayRow, usize) {
    let doc = app.active_doc();
    (
        doc.viewport.scroll_row,
        doc.cursors().primary().position.get(),
    )
}

fn pane_col(editor: Rect, input: MouseInput) -> u16 {
    input
        .column
        .clamp(editor.x, editor.right().saturating_sub(1))
        .saturating_sub(editor.x)
}

fn extend_drag_to(app: &mut App, anchor: usize, col: u16, row: u16) {
    let Some((offset, desired_col)) = hit_test(app, app.active_doc(), row, col) else {
        return;
    };
    extend_drag_cursor(app.active_doc_mut(), anchor, offset, desired_col);
}

fn arm_autoscroll(app: &mut App, input: MouseInput) {
    let generation = app.pointer.hold(input);
    app.timers.arm(
        TimerKey::from(TimerMsgKey::DragAutoscroll),
        DRAG_AUTOSCROLL_INTERVAL,
        Msg::Timer {
            key: TimerMsgKey::DragAutoscroll,
            generation: generation.raw(),
        },
    );
}

pub(crate) fn end_drag(app: &mut App) {
    app.pointer.end_drag();
    cancel_autoscroll_timer(app);
}

fn end_drag_autoscroll(app: &mut App) {
    app.pointer.release();
    cancel_autoscroll_timer(app);
}

fn cancel_autoscroll_timer(app: &mut App) {
    app.timers
        .cancel(TimerKey::from(TimerMsgKey::DragAutoscroll));
}

pub(crate) fn autoscroll_tick(app: &mut App, generation: DragHoldGen) {
    let Some(input) = app.pointer.held_for(generation) else {
        return;
    };
    match app.pointer.drag() {
        Some(Drag::Editor(drag)) if editor_drag_is_live(app, drag) => {
            handle_left_drag(app, drag.anchor, input);
        }
        _ => end_text_drag(app),
    }
}
