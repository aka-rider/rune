//! With word wrap off, one 1 MiB line is one display row: a frame, a key
//! press and a replace preview there must cost what the viewport shows, not
//! what the line holds.

use std::time::{Duration, Instant};

use rune_core::coords::VisualCol;
use rune_syntax::wrap::WrapMode;
use rune_tui::keymap::{KeyCode, Mods};
use rune_tui::render;

use rune_tui::app::FrameSize;
use rune_tui::layout;
use rune_tui::pointer::{MouseButton, MouseKind};

use crate::support::{
    RENDER_FRAMES, VIEWPORT, app_for, average_frame_cost, build_megabyte_line_fixture, mouse,
    press, press_with,
};

/// Measured on a Linux VM (release profile): 0.02 ms per frame at the end of
/// the line, 7 ms per key press there, against 430 ms and 160 ms before the
/// frame was windowed to the visible columns and the caret column was read
/// from the wrap segment's column index. The frame budget is wide; the key
/// budget is about 4x, since a key press still copies and reparses the
/// whole document by design.
const MEGABYTE_LINE_FRAME_BUDGET: Duration = Duration::from_micros(250);
const MEGABYTE_LINE_KEY_BUDGET: Duration = Duration::from_millis(30);
const MEGABYTE_LINE_DRAG_BUDGET: Duration = Duration::from_millis(1);

fn megabyte_line_app() -> rune_tui::app::App {
    let mut app = app_for(&build_megabyte_line_fixture(), "/x/long.md");
    app.active_doc_mut().viewport.wrap_mode = WrapMode::Off;
    app.sync_view();
    press(&mut app, KeyCode::End);
    assert!(
        app.active_doc().viewport.scroll_col.0 > 1_000_000,
        "the caret must sit at the far end of the line, or this gate measures nothing"
    );
    app
}

#[ignore = "This is a wall-clock bound that must ONLY run via the explicit \
            release invocation in Make (rust-perf-guard). It is inherently \
            flaky inside ordinary parallel debug `cargo nextest run` and is marked \
            #[ignore] for that reason."]
#[test]
fn render_frame_cost_under_budget_at_either_end_of_a_megabyte_unwrapped_line() {
    let mut app = megabyte_line_app();
    let at_end = average_frame_cost(&app);
    press(&mut app, KeyCode::Home);
    assert_eq!(app.active_doc().viewport.scroll_col.0, 0);
    let at_start = average_frame_cost(&app);

    for (place, per_frame) in [("end", at_end), ("start", at_start)] {
        assert!(
            per_frame < MEGABYTE_LINE_FRAME_BUDGET,
            "average render::build_rows cost at the {place} of a 1 MiB unwrapped line was \
             {:.3} ms over {RENDER_FRAMES} frames (budget: {:.3} ms)",
            per_frame.as_secs_f64() * 1_000.0,
            MEGABYTE_LINE_FRAME_BUDGET.as_secs_f64() * 1_000.0
        );
    }
}

#[ignore = "This is a wall-clock bound that must ONLY run via the explicit \
            release invocation in Make (rust-perf-guard). It is inherently \
            flaky inside ordinary parallel debug `cargo nextest run` and is marked \
            #[ignore] for that reason."]
#[test]
fn typing_and_moving_at_the_end_of_a_megabyte_unwrapped_line_stay_under_budget() {
    let mut app = megabyte_line_app();
    let keys = [
        KeyCode::Char('x'),
        KeyCode::Left,
        KeyCode::Char('y'),
        KeyCode::Right,
    ];

    let start = Instant::now();
    for key in keys {
        press(&mut app, key);
    }
    let per_key = start.elapsed() / u32::try_from(keys.len()).unwrap_or(1);

    assert!(
        app.active_doc().buffer().content().ends_with("yx\n"),
        "the key presses must have typed at the end of the line, or this gate measures nothing"
    );
    assert!(
        per_key < MEGABYTE_LINE_KEY_BUDGET,
        "average key press cost at the end of a 1 MiB unwrapped line was {:.2} ms \
         (budget: {:.0} ms)",
        per_key.as_secs_f64() * 1_000.0,
        MEGABYTE_LINE_KEY_BUDGET.as_secs_f64() * 1_000.0
    );
}

#[ignore = "This is a wall-clock bound that must ONLY run via the explicit \
            release invocation in Make (rust-perf-guard). It is inherently \
            flaky inside ordinary parallel debug `cargo nextest run` and is marked \
            #[ignore] for that reason."]
#[test]
fn up_and_down_onto_the_end_of_a_megabyte_unwrapped_line_stay_under_budget() {
    let mut app = app_for(
        &format!("above\n{}below\n", build_megabyte_line_fixture()),
        "/x/long.md",
    );
    app.active_doc_mut().viewport.wrap_mode = WrapMode::Off;
    app.sync_view();
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::End);
    let end_of_line = app.active_doc().cursors().primary().position.get();

    let keys = [KeyCode::Up, KeyCode::Down, KeyCode::Down, KeyCode::Up];
    let start = Instant::now();
    for key in keys {
        press(&mut app, key);
    }
    let per_key = start.elapsed() / u32::try_from(keys.len()).unwrap_or(1);

    assert!(
        end_of_line > 1_000_000,
        "the caret must start at the far end of the long line, or this gate measures nothing"
    );
    assert_eq!(
        app.active_doc().cursors().primary().position.get(),
        end_of_line,
        "Up, Down, Down, Up must come back to the end of the long line"
    );
    assert!(
        per_key < MEGABYTE_LINE_KEY_BUDGET,
        "average Up/Down cost onto the end of a 1 MiB unwrapped line was {:.2} ms \
         (budget: {:.0} ms)",
        per_key.as_secs_f64() * 1_000.0,
        MEGABYTE_LINE_KEY_BUDGET.as_secs_f64() * 1_000.0
    );
}

#[ignore = "This is a wall-clock bound that must ONLY run via the explicit \
            release invocation in Make (rust-perf-guard). It is inherently \
            flaky inside ordinary parallel debug `cargo nextest run` and is marked \
            #[ignore] for that reason."]
#[test]
fn render_frame_cost_under_budget_previewing_a_replacement_along_a_megabyte_unwrapped_line() {
    let mut app = megabyte_line_app();
    let ctrl = Mods {
        ctrl: true,
        ..Mods::NONE
    };
    press_with(&mut app, KeyCode::Char('f'), ctrl);
    for c in "dolor".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press_with(&mut app, KeyCode::Char('r'), ctrl);
    for c in "XY".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    app.active_doc_mut().viewport.scroll_col = VisualCol(900_000);
    let view = app.active_doc().view.clone().expect("a synced view");
    let shown: String = render::build_rows(&app, render::RowSource::Shown, &view)
        .iter()
        .flatten()
        .map(|cell| cell.text.as_str())
        .collect();
    assert!(
        shown.contains("XY"),
        "the frame must preview the replacement far along the line, or this gate measures \
         nothing: {shown:?}"
    );

    let per_frame = average_frame_cost(&app);

    assert!(
        per_frame < MEGABYTE_LINE_FRAME_BUDGET,
        "average render::build_rows cost previewing a replacement along a 1 MiB unwrapped line \
         was {:.3} ms over {RENDER_FRAMES} frames (budget: {:.3} ms)",
        per_frame.as_secs_f64() * 1_000.0,
        MEGABYTE_LINE_FRAME_BUDGET.as_secs_f64() * 1_000.0
    );
}

#[ignore = "This is a wall-clock bound that must ONLY run via the explicit \
            release invocation in Make (rust-perf-guard). It is inherently \
            flaky inside ordinary parallel debug `cargo nextest run` and is marked \
            #[ignore] for that reason."]
#[test]
fn dragging_a_selection_along_the_end_of_a_megabyte_unwrapped_line_stays_under_budget() {
    let mut app = megabyte_line_app();
    app.frame = Some(FrameSize::new(VIEWPORT.0, VIEWPORT.1));
    app.sync_view();
    let editor = layout::geometry(app.frame_area(), &app).editor;
    mouse(
        &mut app,
        MouseKind::Down(MouseButton::Left),
        editor.x + 10,
        editor.y,
    );
    let anchor = app.active_doc().cursors().primary().position.get();

    let columns = 11..editor.width / 2;
    let start = Instant::now();
    for column in columns.clone() {
        mouse(
            &mut app,
            MouseKind::Drag(MouseButton::Left),
            editor.x + column,
            editor.y,
        );
    }
    let per_event = start.elapsed() / u32::from(columns.end - columns.start);

    let head = app.active_doc().cursors().primary().position.get();
    assert!(
        anchor > 1_000_000 && head > anchor,
        "the drag must select far along the line, or this gate measures nothing: \
         {anchor}..{head}"
    );
    assert!(
        per_event < MEGABYTE_LINE_DRAG_BUDGET,
        "average drag event cost at the end of a 1 MiB unwrapped line was {:.3} ms \
         (budget: {:.3} ms)",
        per_event.as_secs_f64() * 1_000.0,
        MEGABYTE_LINE_DRAG_BUDGET.as_secs_f64() * 1_000.0
    );
}
