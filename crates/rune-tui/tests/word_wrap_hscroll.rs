#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

//! With word wrap off, the horizontal wheel (and shift+wheel) scrolls the view
//! sideways on its own, and the view stays there until the caret moves.

mod tui_edit_common;

use rune_tui::app::{self, App};
use rune_tui::keymap::{KeyCode, Mods};
use rune_tui::pointer::{MouseButton, MouseInput, MouseKind};
use rune_tui::runtime::{Effects, Msg, TimerMsgKey};

use tui_edit_common::{ALT, HEIGHT, WIDTH, app_for, press};

fn long_line() -> String {
    format!("{}\n", "word ".repeat(100))
}

fn wrap_off_app() -> App {
    let mut app = app_for(&long_line(), 0);
    app.frame = Some(rune_tui::app::FrameSize::new(WIDTH, HEIGHT));
    press(&mut app, KeyCode::Char('z'), ALT);
    app
}

fn wheel(app: &mut App, kind: MouseKind, shift: bool) {
    let mut effects = Effects::default();
    app::update(
        app,
        Msg::Mouse(MouseInput {
            kind,
            column: 10,
            row: 4,
            shift,
            alt: false,
            ctrl: false,
        }),
        &mut effects,
    );
}

fn scroll_col(app: &App) -> usize {
    app.active_doc().viewport.scroll_col.0
}

#[test]
fn the_horizontal_wheel_scrolls_an_unwrapped_line_sideways_and_back() {
    let mut app = wrap_off_app();

    wheel(&mut app, MouseKind::ScrollRight, false);
    let right = scroll_col(&app);
    assert!(right > 0, "scroll right moved nothing");

    wheel(&mut app, MouseKind::ScrollLeft, false);
    assert!(scroll_col(&app) < right, "scroll left moved nothing");
}

#[test]
fn shift_and_the_vertical_wheel_scroll_sideways_too() {
    let mut app = wrap_off_app();

    wheel(&mut app, MouseKind::ScrollDown, true);
    let right = scroll_col(&app);
    assert!(right > 0);

    wheel(&mut app, MouseKind::ScrollUp, true);
    assert!(scroll_col(&app) < right);
}

#[test]
fn the_view_stays_scrolled_while_the_caret_stays_and_returns_when_the_caret_moves() {
    let mut app = wrap_off_app();
    wheel(&mut app, MouseKind::ScrollRight, false);
    wheel(&mut app, MouseKind::ScrollRight, false);
    let scrolled = scroll_col(&app);
    assert!(scrolled > 0);

    app.sync_view();
    assert_eq!(scroll_col(&app), scrolled, "a redraw undid the scroll");

    press(&mut app, KeyCode::Right, Mods::NONE);
    assert_eq!(
        scroll_col(&app),
        0,
        "moving the caret did not bring it back"
    );
}

#[test]
fn scrolling_stops_at_the_end_of_the_text() {
    let mut app = wrap_off_app();

    for _ in 0..500 {
        wheel(&mut app, MouseKind::ScrollRight, false);
    }

    assert!(scroll_col(&app) < long_line().len());
}

const TEXT_ROW: u16 = 2;
const PAST_THE_RIGHT_EDGE: u16 = WIDTH - 1;

fn mouse(app: &mut App, kind: MouseKind, column: u16) {
    let mut effects = Effects::default();
    app::update(
        app,
        Msg::Mouse(MouseInput {
            kind,
            column,
            row: TEXT_ROW,
            shift: false,
            alt: false,
            ctrl: false,
        }),
        &mut effects,
    );
    app.sync_view();
}

fn deliver(app: &mut App, msg: Msg) {
    let mut effects = Effects::default();
    app::update(app, msg, &mut effects);
    app.sync_view();
}

fn in_flight_tick(app: &App) -> Msg {
    app.take_armed_timer(TimerMsgKey::DragAutoscroll)
        .expect("the held pointer armed a tick")
}

fn autoscroll_tick(app: &mut App) {
    let tick = in_flight_tick(app);
    deliver(app, tick);
}

fn selection_end(app: &App) -> usize {
    app.active_doc().cursors().primary().position.get()
}

fn drag_past_the_right_edge() -> App {
    let mut app = wrap_off_app();
    mouse(&mut app, MouseKind::Down(MouseButton::Left), 10);
    mouse(
        &mut app,
        MouseKind::Drag(MouseButton::Left),
        PAST_THE_RIGHT_EDGE,
    );
    app
}

#[test]
fn dragging_a_selection_past_the_right_edge_scrolls_the_view_and_extends_it() {
    let app = drag_past_the_right_edge();

    assert!(scroll_col(&app) > 0, "the view did not follow the pointer");
    assert!(
        selection_end(&app) > 60,
        "the selection stopped short of the edge"
    );
}

#[test]
fn a_held_pointer_keeps_scrolling_on_each_timer_tick() {
    let mut app = drag_past_the_right_edge();
    let (col, end) = (scroll_col(&app), selection_end(&app));

    autoscroll_tick(&mut app);

    assert!(scroll_col(&app) > col, "a tick did not scroll");
    assert!(
        selection_end(&app) > end,
        "a tick did not extend the selection"
    );
}

#[test]
fn a_tick_after_the_button_is_released_does_nothing() {
    let mut app = drag_past_the_right_edge();
    let in_flight = in_flight_tick(&app);
    mouse(
        &mut app,
        MouseKind::Up(MouseButton::Left),
        PAST_THE_RIGHT_EDGE,
    );
    let (col, end) = (scroll_col(&app), selection_end(&app));

    deliver(&mut app, in_flight);

    assert_eq!((scroll_col(&app), selection_end(&app)), (col, end));
}

#[test]
fn a_tick_after_the_pointer_came_back_into_the_pane_does_not_replay_the_old_drag() {
    let mut app = drag_past_the_right_edge();
    let in_flight = in_flight_tick(&app);
    mouse(&mut app, MouseKind::Drag(MouseButton::Left), 20);
    let (col, end) = (scroll_col(&app), selection_end(&app));

    deliver(&mut app, in_flight);
    mouse(&mut app, MouseKind::Up(MouseButton::Left), 20);

    assert_eq!(
        (scroll_col(&app), selection_end(&app)),
        (col, end),
        "the tick replayed the stale beside-the-pane pointer"
    );
}

#[test]
fn a_wrapped_view_has_nothing_to_scroll_sideways() {
    let mut app = app_for(&long_line(), 0);
    app.frame = Some(rune_tui::app::FrameSize::new(WIDTH, HEIGHT));

    wheel(&mut app, MouseKind::ScrollRight, false);

    assert_eq!(scroll_col(&app), 0);
}

#[test]
fn an_edit_that_leaves_the_caret_where_it_was_still_brings_the_view_back_to_it() {
    let mut app = wrap_off_app();
    wheel(&mut app, MouseKind::ScrollRight, false);
    wheel(&mut app, MouseKind::ScrollRight, false);
    assert!(scroll_col(&app) > 0);

    let mut effects = Effects::default();
    for code in [KeyCode::Char('x'), KeyCode::Backspace] {
        app::update(
            &mut app,
            Msg::Key(tui_edit_common::key(code, Mods::NONE)),
            &mut effects,
        );
    }
    app.sync_view();

    assert_eq!(
        scroll_col(&app),
        0,
        "the caret is back at its old offset but the buffer changed under it"
    );
}

fn select_all_then_type_x(app: &mut App) {
    press(app, KeyCode::Char('a'), tui_edit_common::SUP);
    press(app, KeyCode::Char('x'), Mods::NONE);
}

#[test]
fn a_tick_after_select_all_does_not_replay_the_drag() {
    let mut app = drag_past_the_right_edge();
    let in_flight = in_flight_tick(&app);
    press(&mut app, KeyCode::Char('a'), tui_edit_common::SUP);
    let len = app.active_doc().buffer().len();

    deliver(&mut app, in_flight);

    let selection = app.active_doc().cursors().primary().selection_range();
    assert_eq!((selection.0.get(), selection.1.get()), (0, len));
}

#[test]
fn a_tick_after_a_keyboard_edit_does_not_replay_a_drag_anchored_in_the_old_text() {
    let mut app = drag_past_the_right_edge();
    let in_flight = in_flight_tick(&app);
    select_all_then_type_x(&mut app);

    deliver(&mut app, in_flight);

    assert_eq!(app.active_doc().buffer().content(), "x");
    assert_eq!(app.active_doc().cursors().primary().position.get(), 1);
}

#[test]
fn a_paste_during_a_held_drag_ends_it_so_the_next_tick_cannot_replay_the_old_anchor() {
    let mut app = drag_past_the_right_edge();
    let in_flight = in_flight_tick(&app);
    let mut effects = Effects::default();
    app::update(&mut app, Msg::Paste("x".to_string()), &mut effects);
    let after_paste = app.active_doc().buffer().content().to_string();

    deliver(&mut app, in_flight);

    assert_eq!(app.active_doc().buffer().content(), after_paste);
    assert!(app.pointer.drag().is_none());
}
