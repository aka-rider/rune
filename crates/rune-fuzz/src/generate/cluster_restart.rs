use proptest::prelude::*;
use proptest::sample::select;

use rune_tui::keymap::{KeyCode, KeyInput, Mods};

use crate::action::Action;

use super::palette::{ENTER_KEY, TYPE_PALETTE};

const NEW_DRAFT_KEY: KeyInput = KeyInput {
    code: KeyCode::Char('n'),
    mods: Mods {
        shift: false,
        alt: false,
        ctrl: true,
        sup: false,
    },
};

const CLOSE_KEY: KeyInput = KeyInput {
    code: KeyCode::Char('w'),
    mods: Mods {
        shift: false,
        alt: false,
        ctrl: true,
        sup: false,
    },
};

const DISCARD_KEY: KeyInput = KeyInput {
    code: KeyCode::Char('d'),
    mods: Mods::NONE,
};

fn new_draft_with(text: &str) -> Vec<Action> {
    vec![
        Action::Key(NEW_DRAFT_KEY),
        Action::Key(ENTER_KEY),
        Action::Type(text.to_string()),
    ]
}

fn discard_active() -> Vec<Action> {
    vec![Action::Key(CLOSE_KEY), Action::Key(DISCARD_KEY)]
}

pub(super) fn cluster_restart() -> impl Strategy<Value = Vec<Action>> {
    prop_oneof![
        2 => Just(vec![Action::Restart]),
        1 => Just(vec![Action::RestartDegraded]),
        2 => (select(TYPE_PALETTE), select(TYPE_PALETTE)).prop_map(|(stranded, typed)| {
            let mut actions = new_draft_with(stranded);
            actions.push(Action::DeliverDbAll);
            actions.push(Action::RestartDegraded);
            actions.extend(new_draft_with(typed));
            actions.push(Action::Restart);
            actions
        }),
        4 => select(TYPE_PALETTE).prop_map(|text| {
            let mut actions = new_draft_with(text);
            actions.push(Action::Restart);
            actions
        }),
        3 => select(TYPE_PALETTE).prop_map(|text| {
            let mut actions = new_draft_with(text);
            actions.extend(discard_active());
            actions.push(Action::Restart);
            actions
        }),
        3 => select(TYPE_PALETTE).prop_map(|text| {
            let mut actions = new_draft_with(text);
            actions.push(Action::DeliverDbAll);
            actions.extend(discard_active());
            actions.push(Action::Restart);
            actions
        }),
        2 => (select(TYPE_PALETTE), select(TYPE_PALETTE)).prop_map(|(kept, doomed)| {
            let mut actions = new_draft_with(kept);
            actions.push(Action::DeliverDbAll);
            actions.extend(new_draft_with(doomed));
            actions.push(Action::DeliverDbAll);
            actions.extend(discard_active());
            actions.push(Action::Restart);
            actions
        }),
    ]
}
