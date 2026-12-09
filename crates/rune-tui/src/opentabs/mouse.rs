use ratatui::layout::Rect;

use crate::app::App;
use crate::commands::mouse::WHEEL_ROWS;
use crate::explorer_preview::Promotion;
use crate::focus::FocusChange;
use crate::pane::Pane;
use crate::pointer::{MouseButton, MouseInput, MouseKind};
use crate::runtime::Effects;

fn pane_rect(app: &App) -> Rect {
    let area = app.frame_area();
    crate::layout::geometry(area, app).tabs_inner
}

pub(crate) fn mouse(app: &mut App, input: MouseInput, effects: &mut Effects) {
    match input.kind {
        MouseKind::ScrollUp => scroll(app, -WHEEL_ROWS),
        MouseKind::ScrollDown => scroll(app, WHEEL_ROWS),
        MouseKind::Down(MouseButton::Left) => mouse_down(app, input, effects),
        _ => {}
    }
}

fn scroll(app: &mut App, delta: isize) {
    let rect = pane_rect(app);
    let len = app.documents.order().len();
    app.tabs
        .nav
        .scroll_by(delta, len, super::entry_rows(app, rect));
}

fn promote_preview(app: &mut App, effects: &mut Effects) {
    if let Promotion::Promoted(_) = crate::explorer_preview::promote(app, effects) {
        app.set_focus_pane(Pane::Editor, effects).ignore_refused();
    }
}

fn mouse_down(app: &mut App, input: MouseInput, effects: &mut Effects) {
    let rect = pane_rect(app);
    let row = input.row.checked_sub(rect.y);
    if row.is_some_and(|row| super::preview_row(app, rect) == Some(usize::from(row))) {
        promote_preview(app, effects);
        return;
    }
    let index = row.and_then(|row| super::entry_at(app, rect, row));

    let Some(index) = index else {
        app.pointer.end_click_run();
        app.set_focus_pane(Pane::Tabs, effects).ignore_refused();
        return;
    };

    let now = app.clock.now();
    let count = app
        .pointer
        .register_row_click(now, input.column, input.row, index);

    if app.set_focus_pane(Pane::Tabs, effects) == FocusChange::Refused {
        return;
    }
    super::select_index(app, index);
    if count >= 2 {
        super::activate(app, effects);
    }
}
