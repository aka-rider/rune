//! Unit tests for `NAV-PROGRESS`. Same controlled-experiment pattern as
//! every other file here: a hand-built pair in which the key changed
//! nothing must fire, and companions that changed one visible thing must
//! stay silent.

use rune_core::coords::DisplayRow;
use rune_fuzz::invariant::nav_progress;
use rune_fuzz::snapshot::Snapshot;
use rune_fuzz::step::{MsgTag, StepCtx};
use rune_tui::document::ReadOnly;
use rune_tui::focus::FocusTarget;
use rune_tui::keymap::{Command, Extend, KeyCode, Mods, Motion};

use crate::support::{base_ctx, base_snapshot, collapsed_cursor, key};

const CONTENT: &str = "ab\ncd\nef\n";

fn motion_ctx(motion: Motion, extend: Extend) -> StepCtx {
    let mut ctx = base_ctx();
    ctx.msg = MsgTag::Key {
        input: key(KeyCode::Down, Mods::NONE),
        command: Some(Command::Motion(motion, extend)),
    };
    ctx
}

fn down() -> StepCtx {
    motion_ctx(Motion::LineDown, Extend::No)
}

fn up() -> StepCtx {
    motion_ctx(Motion::LineUp, Extend::No)
}

fn with_caret(position: usize) -> Snapshot {
    let mut snap = base_snapshot(CONTENT);
    snap.cursors = vec![collapsed_cursor(1, position)];
    snap.caret_display_row = DisplayRow(CONTENT[..position].matches('\n').count());
    snap
}

fn posted(snap: &Snapshot, text: &str) -> Snapshot {
    let mut after = snap.clone();
    after.message_posts += 1;
    after.newest_message = Some(text.to_string());
    after
}

#[test]
fn nav_progress_detects_a_down_that_changes_nothing() {
    let snap = with_caret(4);
    let v = nav_progress(&snap, &snap, &down()).expect("nothing changed");
    assert_eq!(v.id, "NAV-PROGRESS");
}

#[test]
fn nav_progress_detects_an_up_that_changes_nothing_on_the_first_line() {
    let snap = with_caret(1);
    assert!(nav_progress(&snap, &snap, &up()).is_some());
}

#[test]
fn nav_progress_detects_a_down_that_changes_nothing_at_the_buffer_end() {
    let snap = with_caret(CONTENT.len());
    assert!(nav_progress(&snap, &snap, &down()).is_some());
}

#[test]
fn nav_progress_detects_every_vertical_motion_that_changes_nothing() {
    let snap = with_caret(4);
    for motion in [
        Motion::LineUp,
        Motion::LineDown,
        Motion::PageUp,
        Motion::PageDown,
    ] {
        for extend in [Extend::No, Extend::Yes] {
            let ctx = motion_ctx(motion, extend);
            assert!(
                nav_progress(&snap, &snap, &ctx).is_some(),
                "{motion:?} {extend:?} changed nothing"
            );
        }
    }
}

#[test]
fn nav_progress_detects_a_multi_cursor_set_that_changes_nothing() {
    let mut snap = with_caret(4);
    snap.cursors.push(collapsed_cursor(2, 7));
    assert!(nav_progress(&snap, &snap, &down()).is_some());
}

#[test]
fn nav_progress_detects_a_down_that_moves_the_caret_up() {
    assert!(nav_progress(&with_caret(4), &with_caret(1), &down()).is_some());
}

#[test]
fn nav_progress_accepts_a_caret_that_moved_with_the_key() {
    assert_eq!(nav_progress(&with_caret(1), &with_caret(4), &down()), None);
    assert_eq!(nav_progress(&with_caret(4), &with_caret(1), &up()), None);
}

#[test]
fn nav_progress_accepts_the_notice_that_the_document_ends() {
    let before = with_caret(CONTENT.len());
    assert_eq!(
        nav_progress(&before, &posted(&before, "End of document"), &down()),
        None
    );
    let first_line = with_caret(1);
    assert_eq!(
        nav_progress(
            &first_line,
            &posted(&first_line, "Start of document"),
            &up()
        ),
        None
    );
}

#[test]
fn nav_progress_detects_a_down_that_only_scrolled_while_the_caret_is_stuck() {
    let before = with_caret(4);
    let mut after = before.clone();
    after.painted.scroll_row = DisplayRow(1);
    assert!(nav_progress(&before, &after, &down()).is_some());
}

#[test]
fn nav_progress_detects_an_up_that_only_scrolled_while_the_caret_is_stuck() {
    let before = with_caret(4);
    let mut after = before.clone();
    after.painted.scroll_row = DisplayRow(1);
    assert!(nav_progress(&before, &after, &up()).is_some());
}

#[test]
fn nav_progress_detects_an_unrelated_message_standing_in_for_movement() {
    let before = with_caret(4);
    assert!(nav_progress(&before, &posted(&before, "End of document"), &down()).is_some());
    let at_end = with_caret(CONTENT.len());
    assert!(nav_progress(&at_end, &posted(&at_end, "saved"), &down()).is_some());
}

#[test]
fn nav_progress_detects_the_wrong_ends_notice() {
    let at_end = with_caret(CONTENT.len());
    assert!(nav_progress(&at_end, &posted(&at_end, "Start of document"), &down()).is_some());
}

#[test]
fn nav_progress_accepts_up_handing_focus_to_the_title() {
    let before = with_caret(1);
    let mut after = before.clone();
    after.focus_target = FocusTarget::Title;
    assert_eq!(nav_progress(&before, &after, &up()), None);
}

#[test]
fn nav_progress_accepts_a_reading_view_that_scrolled() {
    let mut before = with_caret(0);
    before.read_only = ReadOnly::Reading;
    let mut after = before.clone();
    after.painted.scroll_row = DisplayRow(1);
    assert_eq!(nav_progress(&before, &after, &down()), None);
}

#[test]
fn nav_progress_ignores_keys_that_are_not_those_motions() {
    let snap = with_caret(4);
    assert_eq!(nav_progress(&snap, &snap, &base_ctx()), None);
    let ctx = motion_ctx(Motion::CharRight, Extend::No);
    assert_eq!(nav_progress(&snap, &snap, &ctx), None);
}

#[test]
fn nav_progress_ignores_a_key_the_editor_did_not_receive() {
    let mut overlay = with_caret(4);
    overlay.focus_target = FocusTarget::Find;
    assert_eq!(nav_progress(&overlay, &overlay, &down()), None);

    let mut guarded = with_caret(4);
    guarded.modal_open = true;
    assert_eq!(nav_progress(&guarded, &guarded, &down()), None);
}

#[test]
fn nav_progress_detects_an_up_to_the_title_from_a_wrapped_rows_second_row() {
    let mut before = with_caret(1);
    before.caret_display_row = DisplayRow(1);
    let mut after = before.clone();
    after.focus_target = FocusTarget::Title;
    assert!(nav_progress(&before, &after, &up()).is_some());
}

#[test]
fn nav_progress_detects_a_page_motion_that_only_posted_an_unrelated_message() {
    let mut before = with_caret(4);
    before.cursors.push(collapsed_cursor(2, 7));
    let ctx = motion_ctx(Motion::PageDown, Extend::No);
    assert!(nav_progress(&before, &posted(&before, "saved"), &ctx).is_some());
    assert!(nav_progress(&before, &posted(&before, "Start of document"), &ctx).is_some());
    assert_eq!(
        nav_progress(&before, &posted(&before, "End of document"), &ctx),
        None
    );
}
