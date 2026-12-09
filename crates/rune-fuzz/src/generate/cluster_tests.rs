//! Tests for the `cluster_*` strategies — split out of `cluster.rs` to keep
//! the parent under the file-size ceiling, the same shape `decode_cmd_tests.rs`
//! already uses elsewhere in the workspace.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

use crate::driver;

use super::super::palette::{CTRL_B_KEY, CTRL_C_KEY, CTRL_E_KEY, CTRL_T_KEY, F2_KEY};
use super::*;
use rune_tui::keymap::{KeyCode, KeyInput, Mods};

/// `cluster_highlight`'s own doc comment claims its `Key('h')` edit is
/// mandatory, but `Action::Key` only reaches the buffer while
/// `focus == Pane::Editor`. Its leading actions must therefore restore
/// Editor focus from whatever pane a preceding cluster left it parked on —
/// a state-free reset, not a claim that holds only from one particular
/// starting pane.
///
/// This matrix samples the real `cluster_highlight` strategy once per case
/// and prepends a different parking prefix ahead of it: every pane the
/// generator can park focus on (Title, Explorer, Tabs, Explorer live-search,
/// Messages, a dirty document with the `DirtyQuit` Guard up) plus the
/// fresh-`Editor` base case, the armed-but-unanswered quit chord, and a
/// tiny-terminal probe. Every case must settle with no invariant violation
/// and the guaranteed 'h' edit in the buffer.
///
/// Run this with `cluster_highlight`'s leading reset reverted to a bare
/// `Action::Key(ESCAPE_KEY)` to see it regress: the fresh-Editor case fails
/// because the Escape cascade from the Editor (collapse multicursor,
/// collapse selection, otherwise LEAVE) hands focus to the Explorer on a
/// document with neither, so the 'h' lands in Explorer type-to-search
/// instead of the buffer; the Explorer live-search case fails for a related
/// reason — Escape there only clears the query instead of returning focus.
/// Both leave `final_content` empty instead of `"h"`.
struct ParkCase {
    label: &'static str,
    prefix: Vec<Action>,
    /// What `final_content` must equal once `cluster_highlight` runs after
    /// `prefix`. Every case starts from `""`, so this is `"h"` unless
    /// `prefix` itself lands an edit of its own ahead of the guaranteed one.
    expected_content: &'static str,
}

fn park_cases() -> Vec<ParkCase> {
    vec![
        ParkCase {
            label: "no prefix (fresh Editor)",
            prefix: vec![],
            expected_content: "h",
        },
        ParkCase {
            label: "F2 (Title)",
            prefix: vec![Action::Key(F2_KEY)],
            expected_content: "h",
        },
        ParkCase {
            label: "^B (Explorer)",
            prefix: vec![Action::Key(CTRL_B_KEY)],
            expected_content: "h",
        },
        ParkCase {
            label: "^T (Tabs)",
            prefix: vec![Action::Key(CTRL_T_KEY)],
            expected_content: "h",
        },
        ParkCase {
            label: "^B, 'r' (Explorer live-search)",
            prefix: vec![
                Action::Key(CTRL_B_KEY),
                Action::Key(KeyInput {
                    code: KeyCode::Char('r'),
                    mods: Mods::NONE,
                }),
            ],
            expected_content: "h",
        },
        ParkCase {
            label: "^E (Messages)",
            prefix: vec![Action::Key(CTRL_E_KEY)],
            expected_content: "h",
        },
        ParkCase {
            label: "^C on a clean doc (armed quit chord, focus stays on Editor)",
            prefix: vec![Action::Key(CTRL_C_KEY)],
            expected_content: "h",
        },
        ParkCase {
            label: "'x' edit, ^C (DirtyQuit Guard up)",
            prefix: vec![
                Action::Key(KeyInput {
                    code: KeyCode::Char('x'),
                    mods: Mods::NONE,
                }),
                Action::Key(CTRL_C_KEY),
            ],
            expected_content: "xh",
        },
        ParkCase {
            label: "tiny terminal (Resize to arb_resize's minimum)",
            prefix: vec![Action::Resize(RESIZE_MIN_WIDTH, RESIZE_MIN_HEIGHT)],
            expected_content: "h",
        },
    ]
}

#[test]
fn cluster_highlight_edit_survives_focus_parked_off_editor() {
    let mut runner = TestRunner::default();

    for case in park_cases() {
        let tree = cluster_highlight()
            .new_tree(&mut runner)
            .expect("cluster_highlight strategy generation failed");

        let mut actions = case.prefix;
        actions.extend(tree.current());

        let result = driver::run(driver::DOC_PATH, "", &actions);

        assert_eq!(
            result.violation.as_ref().map(|v| v.id),
            None,
            "[{}] session should settle with no invariant violation",
            case.label
        );
        assert_eq!(
            result.final_content, case.expected_content,
            "[{}] cluster_highlight's guaranteed edit must land the 'h' keystroke in the \
             buffer regardless of where focus was parked beforehand; got {:?} instead",
            case.label, result.final_content
        );
    }
}

#[test]
fn cluster_find_sessions_settle_and_reach_the_replace_field() {
    let mut runner = TestRunner::default();
    let mut replaced_at_least_once = false;

    for _ in 0..48 {
        let tree = cluster_find()
            .new_tree(&mut runner)
            .expect("cluster_find strategy generation failed");
        let actions = tree.current();
        let typed_into_replace = actions
            .iter()
            .position(|action| *action == Action::Key(super::super::palette::REPLACE_KEY_CTRL))
            .is_some_and(|at| matches!(actions.get(at + 1), Some(Action::Type(_))));
        replaced_at_least_once |= typed_into_replace;

        let result = driver::run(driver::DOC_PATH, "dog cat dog", &actions);

        assert_eq!(
            result.violation.as_ref().map(|v| v.id),
            None,
            "a find/replace session must settle with no invariant violation: {actions:?}"
        );
    }
    assert!(
        replaced_at_least_once,
        "48 samples never typed into the Replace field; the cluster no longer covers replace"
    );
}

#[test]
fn a_workspace_find_cluster_answers_the_index_build_right_after_the_query_is_typed() {
    let mut runner = TestRunner::default();
    let mut workspace_clusters = 0;

    for _ in 0..48 {
        let tree = cluster_find()
            .new_tree(&mut runner)
            .expect("cluster_find strategy generation failed");
        let actions = tree.current();
        if actions.first() != Some(&Action::Key(super::super::palette::PROJECT_FIND_KEY_CTRL)) {
            continue;
        }
        workspace_clusters += 1;
        assert!(
            matches!(actions.get(1), Some(Action::Type(_))),
            "the query comes right after the panel opens: {actions:?}"
        );
        assert_eq!(
            actions.get(2..5),
            Some(&[Action::Deliver, Action::Deliver, Action::Deliver][..]),
            "the scan, the read batch and the query must each get their reply: {actions:?}"
        );
    }
    assert!(
        workspace_clusters > 0,
        "48 samples never opened the workspace filter"
    );
}

#[test]
fn clicking_into_the_editor_leaves_the_find_panel_open_and_unfocused() {
    let mut session = driver::Session::open(driver::DOC_PATH, "dog cat dog");
    session.act(Action::Key(super::super::palette::FIND_KEY_CTRL));
    session.act(Action::Type("dog".to_string()));
    for click in click_into_editor() {
        assert!(session.act(click).is_none());
    }

    let snapshot = session.snapshot();
    assert!(snapshot.find_open, "the click does not close the panel");
    assert_eq!(snapshot.focus_target, rune_tui::focus::FocusTarget::Editor);

    let violation = session.act(Action::Key(super::super::palette::ESCAPE_KEY));
    assert!(violation.is_none(), "{violation:?}");
    assert!(!session.snapshot().find_open);
}
