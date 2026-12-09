use proptest::prelude::*;
use proptest::sample::select;

use rune_tui::keymap::KeyInput;
use rune_tui::pointer::{MouseButton, MouseInput, MouseKind};

use crate::action::Action;

use super::palette::{
    EDITOR_CLICK_CELL, ESCAPE_KEY, FIND_CHARS, FIND_KEY_CTRL, FIND_PANEL_KEYS,
    PROJECT_FIND_KEY_CTRL, PROJECT_REPLACE_KEY_CTRL, REPLACE_ALL_KEY, REPLACE_KEY_CTRL,
    RESULTS_KEYS,
};

const INDEX_BUILD_REPLIES: usize = 3;
const REPLACE_WALK_FILES: usize = 3;

fn panel_open() -> impl Strategy<Value = KeyInput> {
    prop_oneof![
        Just(FIND_KEY_CTRL),
        Just(REPLACE_KEY_CTRL),
        Just(PROJECT_FIND_KEY_CTRL),
    ]
}

fn typed() -> impl Strategy<Value = String> {
    proptest::collection::vec(select(FIND_CHARS), 1..=4)
        .prop_map(|chars| chars.into_iter().collect())
}

fn panel_keys(max: usize) -> impl Strategy<Value = Vec<Action>> {
    proptest::collection::vec(select(FIND_PANEL_KEYS), 0..=max)
        .prop_map(|keys| keys.into_iter().map(Action::Key).collect())
}

pub(super) fn click_into_editor() -> [Action; 2] {
    [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ]
    .map(|kind| {
        Action::Mouse(MouseInput {
            kind,
            column: EDITOR_CLICK_CELL.0,
            row: EDITOR_CLICK_CELL.1,
            shift: false,
            alt: false,
            ctrl: false,
        })
    })
}

fn results_visit() -> impl Strategy<Value = Vec<Action>> {
    proptest::bool::ANY.prop_map(|visit| {
        if visit {
            RESULTS_KEYS.iter().copied().map(Action::Key).collect()
        } else {
            Vec::new()
        }
    })
}

fn history_ack() -> impl Strategy<Value = Option<Action>> {
    prop_oneof![
        Just(None),
        Just(Some(Action::Deliver)),
        Just(Some(Action::DeliverHistoryFailure)),
    ]
}

pub(super) fn cluster_find() -> impl Strategy<Value = Vec<Action>> {
    (
        panel_open(),
        typed(),
        panel_keys(6),
        results_visit(),
        proptest::option::of((typed(), panel_keys(3))),
        proptest::bool::weighted(0.4),
        history_ack(),
    )
        .prop_map(|(open, query, keys, results, replace, click, ack)| {
            let mut actions = vec![Action::Key(open), Action::Type(query)];
            if open == PROJECT_FIND_KEY_CTRL {
                actions.extend(std::iter::repeat_n(Action::Deliver, INDEX_BUILD_REPLIES));
            }
            actions.extend(keys);
            if open == PROJECT_FIND_KEY_CTRL {
                actions.extend([Action::SearchDebounce, Action::Deliver, Action::Deliver]);
                actions.extend(results);
                actions.push(Action::Deliver);
            }
            if let Some((replacement, keys)) = replace {
                if open == PROJECT_FIND_KEY_CTRL {
                    actions.push(Action::Key(PROJECT_REPLACE_KEY_CTRL));
                    actions.push(Action::Type(replacement));
                    actions.push(Action::Key(REPLACE_ALL_KEY));
                    for _ in 0..REPLACE_WALK_FILES {
                        actions.extend([Action::Deliver, Action::DeliverDbAll]);
                    }
                } else {
                    actions.push(Action::Key(REPLACE_KEY_CTRL));
                    actions.push(Action::Type(replacement));
                }
                actions.extend(keys);
            }
            if click {
                actions.extend(click_into_editor());
            }
            actions.push(Action::Key(ESCAPE_KEY));
            actions.extend(ack);
            actions
        })
}
