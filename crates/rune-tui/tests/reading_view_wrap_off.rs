//! Reading view with word wrap off: a table keeps every word reachable even
//! though reading view has no sideways scroll.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use rune_tui::app::{self, App};
use rune_tui::document::ReadOnly;
use rune_tui::keymap::{KeyCode, KeyInput, Mods};
use rune_tui::runtime::{Effects, Msg};

mod tui_render_common;
use tui_render_common::{HEIGHT, app_for, full_text};

fn key(code: KeyCode, mods: Mods) -> Msg {
    Msg::Key(KeyInput { code, mods })
}

fn ctrl(c: char) -> Msg {
    key(
        KeyCode::Char(c),
        Mods {
            ctrl: true,
            ..Mods::NONE
        },
    )
}

fn send(app: &mut App, msg: Msg) {
    let mut effects = Effects::default();
    app::update(app, msg, &mut effects);
}

fn alt_z() -> Msg {
    key(
        KeyCode::Char('z'),
        Mods {
            alt: true,
            ..Mods::NONE
        },
    )
}

const CELLS: [&str; 4] = [
    "alpha alpha alpha alpha alpha alpha alpha alpha alpha alpha alpha alpha alpha",
    "bravo bravo bravo bravo bravo bravo bravo bravo bravo bravo bravo bravo bravo",
    "charlie charlie charlie charlie charlie charlie charlie charlie charlie",
    "delta delta delta delta delta delta delta delta delta delta delta delta delta",
];

fn wide_table(prefix: &str, cells: [&str; 4]) -> String {
    let header = format!("{prefix}| h1 | h2 | h3 | h4 |");
    let rule = format!("{prefix}| --- | --- | --- | --- |");
    let row = format!("{prefix}| {} |", cells.join(" | "));
    format!("{header}\n{rule}\n{row}\n")
}

fn reading_view_text_with_wrap_off(content: &str) -> String {
    let mut session = app_for(content, 0, true);
    send(session.app_mut(), alt_z());
    send(session.app_mut(), ctrl('P'));
    assert_eq!(session.app().active_doc().read_only, ReadOnly::Reading);
    session.resize(NARROW, HEIGHT);
    session.app_mut().sync_view();
    full_text(
        &tui_render_common::draw_into(session.app(), NARROW, HEIGHT),
        HEIGHT,
        NARROW,
    )
}

const NARROW: u16 = 40;

fn occurrences(text: &str, word: &str) -> usize {
    text.split_whitespace()
        .filter(|w| w.ends_with(word))
        .count()
}

/// Wrap off keeps a table in its natural grid (a long row scrolls sideways).
/// Reading view has no sideways scroll, so it must wrap tables, including
/// the pivoted list layout a narrow pane collapses a wide table into. Else
/// the right-hand text is cut off with no way to reach it.
#[test]
fn reading_view_shows_every_word_of_a_pivoted_table_when_word_wrap_is_off() {
    let text = reading_view_text_with_wrap_off(&wide_table("", CELLS));
    for cell in CELLS {
        let word = cell.split(' ').next().unwrap();
        assert_eq!(
            occurrences(&text, word),
            cell.split(' ').count(),
            "{word} is cut off in reading view:\n{text}"
        );
    }
}
