#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

//! A selection dragged past the top or bottom of the editor keeps scrolling
//! the view and extending the selection while the pointer is held there.

mod tui_edit_common;

use ratatui::layout::Rect;
use rune_tui::app::{self, App, FrameSize};
use rune_tui::layout;
use rune_tui::pointer::{MouseButton, MouseInput, MouseKind};
use rune_tui::runtime::{Effects, Msg, TimerMsgKey};

use tui_edit_common::{HEIGHT, WIDTH, app_for};

const LINES: usize = 200;

fn lines() -> String {
    (0..LINES).map(|n| format!("line {n}\n")).collect()
}

fn editor(app: &App) -> Rect {
    layout::geometry(app.frame_area(), app).editor
}

fn app_in_the_middle() -> App {
    let mut app = app_for(&lines(), 0);
    app.frame = Some(FrameSize::new(WIDTH, HEIGHT));
    app.sync_view();
    let middle = editor(&app).height as usize;
    app.active_doc_mut().viewport.scroll_row = rune_core::coords::DisplayRow(middle * 3);
    app.active_doc_mut().viewport.mode = rune_tui::viewport::ScrollMode::Independent;
    app.sync_view();
    app
}

fn mouse(app: &mut App, kind: MouseKind, row: u16) {
    let mut effects = Effects::default();
    app::update(
        app,
        Msg::Mouse(MouseInput {
            kind,
            column: editor(app).x + 2,
            row,
            shift: false,
            alt: false,
            ctrl: false,
        }),
        &mut effects,
    );
    app.sync_view();
}

fn autoscroll_tick(app: &mut App) {
    let mut effects = Effects::default();
    app::update(
        app,
        Msg::Timer {
            key: TimerMsgKey::DragAutoscroll,
            generation: 0,
        },
        &mut effects,
    );
    app.sync_view();
}

fn scroll_row(app: &App) -> usize {
    app.active_doc().viewport.scroll_row.0
}

fn selection_end(app: &App) -> usize {
    app.active_doc().cursors().primary().position.get()
}

fn drag_from_the_middle_to(row: impl Fn(Rect) -> u16) -> App {
    let mut app = app_in_the_middle();
    let area = editor(&app);
    mouse(
        &mut app,
        MouseKind::Down(MouseButton::Left),
        area.y + area.height / 2,
    );
    mouse(&mut app, MouseKind::Drag(MouseButton::Left), row(area));
    app
}

fn below(area: Rect) -> u16 {
    area.bottom()
}

fn above(area: Rect) -> u16 {
    area.y.saturating_sub(1)
}

#[test]
fn dragging_past_the_bottom_scrolls_down_and_extends_the_selection() {
    let mut app = app_in_the_middle();
    let area = editor(&app);
    mouse(
        &mut app,
        MouseKind::Down(MouseButton::Left),
        area.y + area.height / 2,
    );
    let (scrolled, end) = (scroll_row(&app), selection_end(&app));

    mouse(&mut app, MouseKind::Drag(MouseButton::Left), below(area));

    assert!(scroll_row(&app) > scrolled, "the view did not follow");
    assert!(selection_end(&app) > end, "the selection stopped short");
}

#[test]
fn dragging_past_the_top_scrolls_up_and_extends_the_selection() {
    let mut app = app_in_the_middle();
    let area = editor(&app);
    mouse(
        &mut app,
        MouseKind::Down(MouseButton::Left),
        area.y + area.height / 2,
    );
    let (scrolled, end) = (scroll_row(&app), selection_end(&app));

    mouse(&mut app, MouseKind::Drag(MouseButton::Left), above(area));

    assert!(scroll_row(&app) < scrolled, "the view did not follow");
    assert!(selection_end(&app) < end, "the selection stopped short");
}

#[test]
fn a_held_pointer_below_the_pane_keeps_scrolling_on_each_timer_tick() {
    let mut app = drag_from_the_middle_to(below);
    let (scrolled, end) = (scroll_row(&app), selection_end(&app));

    autoscroll_tick(&mut app);

    assert!(scroll_row(&app) > scrolled, "a tick did not scroll");
    assert!(selection_end(&app) > end, "a tick did not extend");
}

#[test]
fn a_held_pointer_above_the_pane_keeps_scrolling_on_each_timer_tick() {
    let mut app = drag_from_the_middle_to(above);
    let (scrolled, end) = (scroll_row(&app), selection_end(&app));

    autoscroll_tick(&mut app);

    assert!(scroll_row(&app) < scrolled, "a tick did not scroll");
    assert!(selection_end(&app) < end, "a tick did not extend");
}

#[test]
fn bringing_the_pointer_back_into_the_pane_stops_the_scrolling() {
    let mut app = drag_from_the_middle_to(below);
    let area = editor(&app);
    mouse(
        &mut app,
        MouseKind::Drag(MouseButton::Left),
        area.y + area.height / 2,
    );
    let scrolled = scroll_row(&app);

    autoscroll_tick(&mut app);

    assert_eq!(scroll_row(&app), scrolled);
}

#[test]
fn dragging_below_the_last_row_of_the_document_stops_at_its_end() {
    let mut app = drag_from_the_middle_to(below);

    for _ in 0..LINES * 2 {
        autoscroll_tick(&mut app);
    }

    let len = app.active_doc().buffer().len();
    assert_eq!(selection_end(&app), len);
    assert_eq!(
        scroll_row(&app),
        LINES,
        "the last row stops at the top of the pane"
    );
}
