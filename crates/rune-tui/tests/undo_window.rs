#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::sync::Arc;

use rune_core::buffer::Buffer;
use rune_core::undo::UNDO_WINDOW;
use rune_tui::app::{self, App};
use rune_tui::keymap::{KeyCode, KeyInput, Mods};
use rune_tui::runtime::{Effects, Msg};
use rune_vfs::Mem;

const CTRL: Mods = Mods {
    ctrl: true,
    ..Mods::NONE
};

fn send(app: &mut App, msg: Msg) {
    app::update(app, msg, &mut Effects::default());
    app.sync_view();
}

fn undo(app: &mut App) {
    send(
        app,
        Msg::Key(KeyInput {
            code: KeyCode::Char('z'),
            mods: CTRL,
        }),
    );
}

fn pasted_lines(app: &mut App, count: usize) {
    for n in 0..count {
        send(app, Msg::Paste(format!("{n}\n")));
    }
}

#[test]
fn undo_past_the_window_stops_at_the_oldest_kept_step_and_says_why() {
    let window = usize::from(UNDO_WINDOW);
    let mut app = App::new(Buffer::new(""), None, Arc::new(Mem::new()), None);
    app.active_doc_mut().viewport.set_size(80, 23);
    pasted_lines(&mut app, window + 1);

    for _ in 0..window {
        undo(&mut app);
    }
    assert_eq!(app.active_doc().buffer().content(), "0\n");
    undo(&mut app);

    assert_eq!(
        app.active_doc().buffer().content(),
        "0\n",
        "the first paste fell out of the window"
    );
    assert_eq!(
        rune_tui::messages::newest_text(&app),
        Some("nothing more to undo \u{2014} only the latest 1000 steps are kept")
    );
}

#[test]
fn undo_of_a_journal_that_never_filled_the_window_still_says_nothing_to_undo() {
    let mut app = App::new(Buffer::new(""), None, Arc::new(Mem::new()), None);
    app.active_doc_mut().viewport.set_size(80, 23);
    pasted_lines(&mut app, 1);

    undo(&mut app);
    undo(&mut app);

    assert_eq!(app.active_doc().buffer().content(), "");
    assert_eq!(
        rune_tui::messages::newest_text(&app),
        Some("nothing to undo")
    );
}
