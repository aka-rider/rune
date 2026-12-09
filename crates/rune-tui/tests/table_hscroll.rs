#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

//! With word wrap off, the keyboard alone brings a table wider than the
//! viewport into view column by column: the caret walking to the last cell of
//! a row never leaves the screen, in the revealed row and in its rendered
//! neighbours alike.

mod tui_edit_common;

use ratatui::style::Modifier;
use rune_tui::keymap::{KeyCode, Mods};
use rune_tui::testgrid;

use tui_edit_common::{ALT, HEIGHT, WIDTH, app_for, press};

const NONE: Mods = Mods {
    shift: false,
    alt: false,
    ctrl: false,
    sup: false,
};

fn table_of_width(total: usize) -> String {
    let inner = total - 10;
    let widths = [inner / 3 + inner % 3, inner / 3, inner / 3];
    let row = |glyphs: [char; 3]| {
        let cells: Vec<String> = glyphs
            .iter()
            .zip(widths)
            .map(|(glyph, width)| glyph.to_string().repeat(width))
            .collect();
        format!("| {} |\n", cells.join(" | "))
    };
    let rule = widths
        .iter()
        .map(|width| "-".repeat(width + 2))
        .collect::<Vec<_>>()
        .join("|");
    format!(
        "{}|{rule}|\n{}\ntail\n",
        row(['A', 'B', 'C']),
        row(['d', 'e', 'f'])
    )
}

fn wrap_off(content: &str) -> rune_tui::app::App {
    let mut app = app_for(content, content.len());
    app.frame = Some(rune_tui::app::FrameSize::new(WIDTH, HEIGHT));
    press(&mut app, KeyCode::Char('z'), ALT);
    app
}

fn caret_is_on_screen(app: &rune_tui::app::App) -> bool {
    let buf = testgrid::draw(app, WIDTH, HEIGHT);
    (0..HEIGHT).any(|y| {
        (0..WIDTH).any(|x| {
            buf.cell((x, y))
                .is_some_and(|c| c.modifier.contains(Modifier::REVERSED))
        })
    })
}

fn frame_shows(app: &rune_tui::app::App, glyph: &str) -> bool {
    testgrid::grid(app, WIDTH, HEIGHT)
        .iter()
        .any(|row| row.contains(glyph))
}

fn walk_the_last_row(content: &str, last_glyph: &str) {
    let mut app = wrap_off(content);
    for _ in 0..3 {
        press(&mut app, KeyCode::Up, NONE);
    }
    press(&mut app, KeyCode::Home, NONE);
    let row_len = content.lines().nth(2).expect("data row").chars().count();
    for step in 0..row_len {
        press(&mut app, KeyCode::Right, NONE);
        assert!(caret_is_on_screen(&app), "caret off screen at step {step}");
    }
    assert!(
        frame_shows(&app, last_glyph),
        "the last column never came into view"
    );
}

#[test]
fn the_caret_walking_a_table_three_times_the_viewport_stays_on_screen() {
    walk_the_last_row(&table_of_width(WIDTH as usize * 3), "ff");
}

#[test]
fn the_caret_walking_a_table_one_cell_wider_than_the_viewport_stays_on_screen() {
    walk_the_last_row(&table_of_width(WIDTH as usize + 1), "ff");
}

#[test]
fn end_and_home_carry_the_wide_row_to_its_right_edge_and_back() {
    let content = table_of_width(WIDTH as usize * 3);
    let mut app = wrap_off(&content);
    for _ in 0..3 {
        press(&mut app, KeyCode::Up, NONE);
    }
    press(&mut app, KeyCode::End, NONE);
    assert!(
        app.active_doc().viewport.scroll_col.0 > 0,
        "End did not scroll"
    );
    assert!(caret_is_on_screen(&app));
    assert!(frame_shows(&app, "ff"));

    press(&mut app, KeyCode::Up, NONE);
    assert!(caret_is_on_screen(&app), "Up lost the caret");

    press(&mut app, KeyCode::Home, NONE);
    assert_eq!(
        app.active_doc().viewport.scroll_col.0,
        0,
        "Home did not scroll back"
    );
    assert!(caret_is_on_screen(&app));
    assert!(frame_shows(&app, "dd"));
}
