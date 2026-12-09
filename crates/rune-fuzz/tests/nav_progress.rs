//! `NAV-PROGRESS` driven through a real session: every Up/Down/PageUp/
//! PageDown, extending or not, with one cursor or several, shows the user
//! something — including on the rows of rendered tables wider than the
//! terminal, on a wrapped first line, and at the document's ends.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rune_fuzz::Session;
use rune_tui::keymap::{KeyCode, KeyInput, Mods};

const fn key(code: KeyCode, mods: Mods) -> KeyInput {
    KeyInput { code, mods }
}

const SHIFT: Mods = Mods {
    shift: true,
    ..Mods::NONE
};
const ALT_SUPER: Mods = Mods {
    alt: true,
    sup: true,
    ..Mods::NONE
};
const RIGHT: KeyInput = key(KeyCode::Right, Mods::NONE);
const DOWN: KeyInput = key(KeyCode::Down, Mods::NONE);
const UP: KeyInput = key(KeyCode::Up, Mods::NONE);

const LAST_ROW: &str =
    "| Beta | another quite long description cell to force wrapping in narrow panes | 22 |";
const WIDE_TABLE: &str = "# Wide\n\n\
    | Name | Description | Notes |\n\
    | :--- | :--- | ---: |\n\
    | Alpha | a rather long description that exceeds the usual width of a terminal | 1 |\n\
    | Beta | another quite long description cell to force wrapping in narrow panes | 22 |\n\
    \n\
    after the table\n";

const RICH: &str = "a first line long enough to wrap at a narrow width\n\n\
    | Name | Notes |\n\
    | --- | --- |\n\
    | Alpha | a cell that wraps |\n\
    \n\
    > a quote that also wraps over rows\n\
    \n\
    ```\nfenced code\n```\n\
    \n\
    ---\n\
    \n\
    ![img](missing.png)\n\
    \n\
    | Bob | 22 |\n";

fn caret(session: &Session) -> usize {
    session
        .app()
        .active_doc()
        .cursors()
        .primary()
        .position
        .get()
}

const TABLE_AT_END_OF_FILE: &str = "| Name | Description | Notes |\n\
    | :--- | :--- | ---: |\n\
    | Alpha | a rather long description that exceeds the usual width of a terminal | 1 |\n\
    | Beta | another quite long description cell to force wrapping in narrow panes | 22 |\n";

fn open_at(content: &str, width: u16) -> Session {
    let mut session = Session::open("/doc.md", content);
    assert_eq!(session.resize(width, 24), None);
    session
}

fn open_with_caret_at_end_of_last_row(content: &str, width: u16) -> Session {
    let mut session = open_at(content, width);
    let target = content.find(LAST_ROW).expect("fixture holds the last row") + LAST_ROW.len();
    while caret(&session) < target {
        assert_eq!(session.key(RIGHT), None);
    }
    assert_eq!(caret(&session), target);
    session
}

fn assert_down_makes_progress(content: &str, width: u16) {
    let mut session = open_with_caret_at_end_of_last_row(content, width);
    let before = caret(&session);

    let violation = session.key(DOWN).map(ToString::to_string);

    assert_eq!(violation, None);
    assert!(caret(&session) > before, "Down left the caret at {before}");
}

/// Presses `key` `times` times, failing on the first `NAV-PROGRESS` (or
/// any other) violation.
fn press(session: &mut Session, key: KeyInput, times: usize) {
    for n in 0..times {
        if let Some(v) = session.key(key) {
            panic!("press {n} of {key:?}: {v}");
        }
    }
}

#[test]
fn down_from_the_end_of_a_wide_tables_last_row_makes_progress() {
    assert_down_makes_progress(WIDE_TABLE, 40);
}

#[test]
fn down_from_a_wide_table_ending_the_file_makes_progress() {
    assert_down_makes_progress(TABLE_AT_END_OF_FILE, 85);
}

#[test]
fn up_from_the_second_row_of_a_wrapped_first_line_makes_progress() {
    let mut session = open_at(RICH, 12);
    press(&mut session, DOWN, 1);
    let below = caret(&session);

    press(&mut session, UP, 1);

    assert!(caret(&session) < below, "Up left the caret at {below}");
}

#[test]
fn every_vertical_key_shows_something_across_rich_elements_at_narrow_widths() {
    let keys = [
        key(KeyCode::Down, Mods::NONE),
        key(KeyCode::Down, SHIFT),
        key(KeyCode::PageDown, Mods::NONE),
        key(KeyCode::PageDown, SHIFT),
        key(KeyCode::Up, Mods::NONE),
        key(KeyCode::Up, SHIFT),
        key(KeyCode::PageUp, Mods::NONE),
        key(KeyCode::PageUp, SHIFT),
    ];
    for width in [8, 12, 20, 40] {
        for cursors in [1, 2] {
            for (down, up) in [(keys[0], keys[4]), (keys[2], keys[6])] {
                let mut session = open_at(RICH, width);
                press(&mut session, key(KeyCode::Down, ALT_SUPER), cursors - 1);
                press(&mut session, down, 60);
                press(&mut session, up, 60);
            }
            for extend in [keys[1], keys[3], keys[5], keys[7]] {
                let mut session = open_at(RICH, width);
                press(&mut session, key(KeyCode::Down, ALT_SUPER), cursors - 1);
                press(&mut session, extend, 30);
            }
        }
    }
}
