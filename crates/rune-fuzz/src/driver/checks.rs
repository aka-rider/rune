use rune_tui::app::App;
use rune_tui::document::ReadOnly;
use rune_tui::focus::{self, FocusTarget};
use rune_tui::keymap::{KeyCode, KeyInput, Mods};
use rune_tui::pane::Pane;
use rune_tui::render;

use rune_core::buffer::{Buffer, BufferError};
use rune_core::undo::Step;
use rune_tui::keymap::Command;

use crate::invariant::{self, RedoOvershoot, UndoPress, Violation};
use crate::snapshot::Snapshot;
use crate::step::MsgTag;

use super::session::{Outcome, State};
use super::step_exec::{key_step, step_and_check};

pub(super) fn should_sample(step: usize) -> bool {
    step <= 32 || step.is_multiple_of(8)
}

fn build_rows_or_empty(app: &App) -> Vec<Vec<render::Cell>> {
    app.shown_doc().view.as_ref().map_or_else(Vec::new, |view| {
        render::build_rows(app, render::RowSource::Shown, view)
    })
}

pub(super) fn sync_idempotent_check(app: &mut App) -> Option<Violation> {
    crate::fault::fire_before_sync_idempotent_check();
    let production_rows = build_rows_or_empty(app);
    let rebuilt_rows = {
        let doc = app.shown_doc();
        let forced = doc.doc.force_rebuild(doc.buffer());
        render::build_rows(app, render::RowSource::Shown, &forced)
    };
    if let Some(v) = invariant::sync_idempotent_rebuild(&production_rows, &rebuilt_rows) {
        return Some(v);
    }

    let scroll_before = app.shown_doc().viewport.scroll_row.0;
    app.sync_view();
    let scroll_after = app.shown_doc().viewport.scroll_row.0;
    let rows_after = build_rows_or_empty(app);
    invariant::sync_idempotent(&production_rows, scroll_before, &rows_after, scroll_after)
}

pub(super) fn wrap_rt_check(app: &App, line_count: usize) -> Option<Violation> {
    let view = app.active_doc().view.as_ref()?;
    let content = app.active_doc().buffer().content();
    let line_lens = invariant::wrap_line_lens(&view.wrap, line_count);
    invariant::wrap_rt(content, &view.wrap, &line_lens)
}

fn tab_switch_key(idx: usize) -> Option<KeyInput> {
    const DIGITS: [char; 10] = ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0'];
    Some(KeyInput {
        code: KeyCode::Char(*DIGITS.get(idx)?),
        mods: Mods {
            ctrl: true,
            ..Mods::NONE
        },
    })
}

const ESCAPE: KeyInput = KeyInput {
    code: KeyCode::Escape,
    mods: Mods::NONE,
};

fn guard_up_key(state: &State) -> Option<KeyInput> {
    state.app.guard.is_some().then_some(ESCAPE)
}

fn help_active_key(state: &State) -> Option<KeyInput> {
    (state.app.help_doc == Some(state.app.active)).then_some(KeyInput {
        code: KeyCode::F1,
        mods: Mods::NONE,
    })
}

fn title_focused_key(state: &State) -> Option<KeyInput> {
    (state.app.focus() == Pane::Title).then_some(ESCAPE)
}

fn find_panel_focused_key(state: &State) -> Option<KeyInput> {
    (focus::target(&state.app) == FocusTarget::Find).then_some(ESCAPE)
}

fn palette_focused_key(state: &State) -> Option<KeyInput> {
    (focus::target(&state.app) == FocusTarget::Palette).then_some(ESCAPE)
}

fn filesearch_focused_key(state: &State) -> Option<KeyInput> {
    (focus::target(&state.app) == FocusTarget::FileSearch).then_some(ESCAPE)
}

fn messages_focused_key(state: &State) -> Option<KeyInput> {
    (state.app.focus() == Pane::Messages).then_some(ESCAPE)
}

fn seed_not_active_key(state: &State) -> Option<KeyInput> {
    if state.app.active == state.seed_doc {
        return None;
    }
    let idx = state
        .app
        .documents
        .order()
        .iter()
        .position(|&t| t == state.seed_doc)?;
    tab_switch_key(idx)
}

fn editor_unfocused_key(state: &State) -> Option<KeyInput> {
    (state.app.focus() != Pane::Editor).then_some(KeyInput {
        code: KeyCode::Char('b'),
        mods: Mods {
            ctrl: true,
            ..Mods::NONE
        },
    })
}

fn merge_active_key(state: &State) -> Option<KeyInput> {
    matches!(state.app.merge, rune_tui::merge::MergeState::Active { .. }).then_some(ESCAPE)
}

fn reading_view_key(state: &State) -> Option<KeyInput> {
    (state.app.active_doc().read_only == ReadOnly::Reading).then_some(KeyInput {
        code: KeyCode::Char('P'),
        mods: Mods {
            ctrl: true,
            ..Mods::NONE
        },
    })
}

const RESTORE_STEPS: [fn(&State) -> Option<KeyInput>; 11] = [
    guard_up_key,
    help_active_key,
    title_focused_key,
    find_panel_focused_key,
    palette_focused_key,
    filesearch_focused_key,
    messages_focused_key,
    seed_not_active_key,
    editor_unfocused_key,
    merge_active_key,
    reading_view_key,
];

fn restore_editor_focus(state: &mut State, prev: &mut Snapshot, outcome: &mut Outcome) -> bool {
    for _ in 0..RESTORE_STEPS.len() {
        let mut pressed_any = false;
        for step in RESTORE_STEPS {
            let Some(key) = step(state) else {
                continue;
            };
            pressed_any = true;
            let (msg, tag) = key_step(&state.app, key);
            if step_and_check(state, prev, msg, tag, None, outcome) {
                return true;
            }
        }
        if !pressed_any {
            return false;
        }
    }
    false
}

pub(super) const UNDO_KEY: KeyInput = KeyInput {
    code: KeyCode::Char('z'),
    mods: Mods {
        shift: false,
        alt: false,
        ctrl: false,
        sup: true,
    },
};

pub(super) const REDO_KEY: KeyInput = KeyInput {
    code: KeyCode::Char('z'),
    mods: Mods {
        shift: true,
        alt: false,
        ctrl: false,
        sup: true,
    },
};

fn fail(state: &mut State, outcome: &mut Outcome, violation: Violation) {
    outcome.violation = Some(violation);
    outcome.final_snapshot = Some(Snapshot::capture(&mut state.app, true));
}

fn undo_back_check(
    state: &mut State,
    prev: &mut Snapshot,
    outcome: &mut Outcome,
    first_landing: &Snapshot,
) -> Option<Violation> {
    let (msg, tag) = key_step(&state.app, UNDO_KEY);
    if step_and_check(state, prev, msg, tag, None, outcome) {
        return None;
    }
    invariant::undo_back(first_landing, prev)
}

fn redo_overshoot_check(
    state: &mut State,
    prev: &mut Snapshot,
    outcome: &mut Outcome,
    pre_undo: &Snapshot,
    first_landing: &Snapshot,
) -> Option<Violation> {
    let journal = &state.app.active_doc().journal;
    let redone = journal
        .steps()
        .skip(pre_undo.journal_pos.saturating_sub(journal.floor()))
        .take(prev.journal_pos.saturating_sub(pre_undo.journal_pos));
    let replayed = replay(&pre_undo.content, redone);
    let verdict = invariant::redo_overshoot(&RedoOvershoot {
        pre_undo_pos: pre_undo.journal_pos,
        group: journal.group_of(pre_undo.journal_pos),
        replayed: replayed.as_ref().map(Buffer::content),
        landed: prev,
    });
    verdict.or_else(|| undo_back_check(state, prev, outcome, first_landing))
}

fn replay<'a>(
    content: &str,
    mut steps: impl Iterator<Item = &'a Step>,
) -> Result<Buffer, BufferError> {
    steps.try_fold(Buffer::new(content), |buf, step| {
        rune_core::undo::reapply(&buf, &step.edits)
    })
}

pub(super) fn press_until_journal_pos(
    state: &mut State,
    prev: &mut Snapshot,
    outcome: &mut Outcome,
    key: KeyInput,
    target_pos: usize,
    bound: usize,
) {
    let mut presses = 0usize;
    while outcome.violation.is_none()
        && !state.app.should_quit
        && prev.journal_pos != target_pos
        && presses < bound
    {
        let (msg, tag) = key_step(&state.app, key);
        if step_and_check(state, prev, msg, tag, None, outcome) {
            break;
        }
        presses += 1;
    }
}

pub(super) fn drive_end_of_session_checks(
    state: &mut State,
    prev: &mut Snapshot,
    outcome: &mut Outcome,
    content: &str,
) {
    if outcome.violation.is_none()
        && !state.app.should_quit
        && !state.seed_history_lost
        && prev.journal_floor == 0
        && state.app.documents.contains_key(&state.seed_doc)
        && !restore_editor_focus(state, prev, outcome)
        && state.app.active == state.seed_doc
    {
        let pre_undo = prev.clone();
        let bound = pre_undo.journal_len.saturating_add(8);

        let mut departures: Vec<Snapshot> = Vec::new();
        let mut first_landing: Option<Snapshot> = None;
        let mut presses = 0usize;
        while outcome.violation.is_none()
            && !state.app.should_quit
            && prev.journal_pos != 0
            && presses < bound
        {
            if presses > 0 {
                departures.push(prev.clone());
            }
            let (msg, tag) = key_step(&state.app, UNDO_KEY);
            if step_and_check(state, prev, msg, tag, None, outcome) {
                break;
            }
            if presses == 0 {
                first_landing = Some(prev.clone());
            }
            presses += 1;
        }
        if outcome.violation.is_none()
            && let Some(v) = invariant::undo_total(content, prev)
        {
            fail(state, outcome, v);
        }

        if outcome.violation.is_none() && !state.app.should_quit {
            let mut redo_presses = 0usize;
            while outcome.violation.is_none()
                && !state.app.should_quit
                && prev.journal_pos < pre_undo.journal_pos
                && redo_presses < bound
            {
                let (msg, tag) = key_step(&state.app, REDO_KEY);
                if step_and_check(state, prev, msg, tag, None, outcome) {
                    break;
                }
                if let Some(departed) = departures.pop()
                    && let Some(v) = invariant::undo_round_trip(&departed, prev)
                {
                    fail(state, outcome, v);
                    break;
                }
                redo_presses += 1;
            }
            if outcome.violation.is_none() {
                let verdict = match first_landing {
                    Some(landing) if prev.journal_pos > pre_undo.journal_pos => {
                        redo_overshoot_check(state, prev, outcome, &pre_undo, &landing)
                    }
                    _ => invariant::redo_total(&pre_undo, prev),
                };
                if let Some(v) = verdict {
                    fail(state, outcome, v);
                }
            }
        }
    }
}

pub(super) fn undo_press_check(
    app: &App,
    prev: &Snapshot,
    next: &Snapshot,
    msg: &MsgTag,
) -> Option<Violation> {
    let MsgTag::Key {
        command: Some(Command::Undo),
        ..
    } = msg
    else {
        return None;
    };
    if prev.active != next.active {
        return None;
    }
    let history: Vec<&Step> = app.active_doc().journal.steps().collect();
    invariant::undo_group(&UndoPress {
        history: &history,
        pos_before: prev.journal_pos - prev.journal_floor,
        pos_after: next.journal_pos - prev.journal_floor,
    })
}
