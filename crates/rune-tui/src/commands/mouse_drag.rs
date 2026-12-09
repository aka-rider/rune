use crate::app::App;
use crate::commands::mouse::extend_drag_cursor;
use crate::commands::mouse_hit::hit_test;
use crate::commands::nav_scroll;
use crate::pointer::{Drag, EditorDrag, MouseInput};
use crate::runtime::{Msg, TimerKey, TimerMsgKey};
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
    let geo = crate::layout::geometry(area, app);
    let editor = geo.editor;
    let point = ratatui::layout::Position::new(input.column, input.row);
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
        if !editor.contains(point) {
            return;
        }
    } else {
        // A held pointer reports nothing more, so the tick replays this
        // drag until the button goes up or the pointer comes back.
        app.pointer.hold(input);
        app.timers.arm(
            TimerKey::from(TimerMsgKey::DragAutoscroll),
            DRAG_AUTOSCROLL_INTERVAL,
            Msg::Timer {
                key: TimerMsgKey::DragAutoscroll,
                generation: 0,
            },
        );
        if let Some(rows) = held_past {
            nav_scroll::scroll_lines(app.active_doc_mut(), rows);
        }
    }
    let column = input
        .column
        .clamp(editor.x, editor.right().saturating_sub(1));
    let col = column.saturating_sub(editor.x);
    let row = input
        .row
        .clamp(editor.y, editor.bottom().saturating_sub(1))
        .saturating_sub(editor.y);
    let Some((offset, desired_col)) = hit_test(app, app.active_doc(), row, col) else {
        return;
    };
    let doc = app.active_doc_mut();
    extend_drag_cursor(doc, anchor, offset, desired_col);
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

pub(crate) fn autoscroll_tick(app: &mut App) {
    match (app.pointer.drag(), app.pointer.held()) {
        (Some(Drag::Editor(drag)), Some(input)) if editor_drag_is_live(app, drag) => {
            handle_left_drag(app, drag.anchor, input);
        }
        _ => end_text_drag(app),
    }
}
