use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use rune_tui::keymap::{KeyCode, KeyInput, Mods};
use rune_tui::runtime::{Msg, PasteTarget, TimerMsgKey};

use crate::action::Action;
use crate::guard;
use crate::snapshot::Snapshot;
use crate::step::MsgTag;

use super::super::discharge::{
    discharge_history_ack, discharge_history_failure, discharge_pending_highlight,
    discharge_pending_read, discharge_pending_rename, discharge_pending_reply,
    discharge_pending_save, discharge_pending_trash, drain_one_db_op,
};
use super::super::restart::restart;
use super::super::step_exec::{
    highlight_step, highlight_tree_step, key_step, mouse_step, palette_recents_step, step_and_check,
};
use super::super::store_home::StoreOpen;
use super::super::store_ops::{diverge_disk, drain_all_db_ops};
use super::{Outcome, State};

const FUZZ_DIR_ROOT: &str = "/fuzz/dir";

pub(super) fn apply(state: &mut State, prev: &mut Snapshot, outcome: &mut Outcome, action: Action) {
    match action {
        Action::FailNextSave => {
            state.mem.fail_next_save(io::ErrorKind::PermissionDenied);
        }
        Action::AdvanceClock(millis) => {
            state
                .manual_clock
                .advance(std::time::Duration::from_millis(millis));
        }
        Action::DivergeDisk => {
            diverge_disk(state, prev, outcome);
        }
        Action::Restart => {
            restart(state, prev, outcome, StoreOpen::Healthy);
        }
        Action::RestartDegraded => {
            restart(state, prev, outcome, StoreOpen::Blocked);
        }
        Action::InstallDiffLeft { seed_index } => {
            install_diff_left(state, prev, outcome, seed_index);
        }
        Action::DeliverDb => {
            let bridge = Arc::clone(&state.bridge);
            if let Some((msg, tag)) = drain_one_db_op(state, &bridge) {
                step_and_check(state, prev, msg, tag, None, outcome);
            }
        }
        Action::DeliverDbAll => {
            drain_all_db_ops(state, prev, outcome);
        }
        Action::ConfirmTimeout => {
            if let rune_tui::app::QuitNegotiation::ConfirmArmed(_, generation) = state.app.quit {
                let msg = Msg::Timer {
                    key: TimerMsgKey::QuitConfirm,
                    generation: generation.raw(),
                };
                let tag = MsgTag::ConfirmTimeout {
                    generation: generation.raw() as u32,
                };
                step_and_check(state, prev, msg, tag, None, outcome);
            }
        }
        Action::SearchDebounce => {
            if let Some(msg) = state
                .app
                .take_armed_timer(TimerMsgKey::ProjectSearchDebounce)
            {
                step_and_check(state, prev, msg, MsgTag::SearchDebounce, None, outcome);
            }
        }
        Action::DeliverHistoryFailure => {
            if let Some((msg, tag)) = discharge_history_failure(state) {
                step_and_check(state, prev, msg, tag, None, outcome);
            }
        }
        Action::StaleConfirmTimeout(generation) => {
            let msg = Msg::Timer {
                key: TimerMsgKey::QuitConfirm,
                generation: u64::from(generation),
            };
            let tag = MsgTag::ConfirmTimeout { generation };
            step_and_check(state, prev, msg, tag, None, outcome);
        }
        Action::Deliver => {
            if let Some((msg, tag, source)) = discharge_pending_save(state)
                && step_and_check(state, prev, msg, tag, source, outcome)
            {
                return;
            }
            if let Some((msg, tag)) = discharge_pending_rename(state)
                && step_and_check(state, prev, msg, tag, None, outcome)
            {
                return;
            }
            if let Some((msg, tag)) = discharge_pending_trash(state)
                && step_and_check(state, prev, msg, tag, None, outcome)
            {
                return;
            }
            if let Some((msg, tag)) = discharge_pending_highlight(state)
                && step_and_check(state, prev, msg, tag, None, outcome)
            {
                return;
            }
            if let Some((msg, tag)) = discharge_pending_read(state)
                .or_else(|| discharge_pending_reply(state))
                .or_else(|| discharge_history_ack(state))
            {
                step_and_check(state, prev, msg, tag, None, outcome);
            }
        }
        Action::Key(k) => {
            let (msg, tag) = key_step(&state.app, k);
            step_and_check(state, prev, msg, tag, None, outcome);
        }
        Action::Mouse(m) => {
            let (msg, tag) = mouse_step(m);
            step_and_check(state, prev, msg, tag, None, outcome);
        }
        Action::OpenFileSearch => {
            let (msg, tag) = key_step(&state.app, crate::action::OPEN_FILESEARCH_KEY);
            step_and_check(state, prev, msg, tag, None, outcome);
        }
        Action::PaletteRecentsLoaded {
            generation,
            ok,
            names,
        } => {
            let (msg, tag) = palette_recents_step(state, generation, ok, names);
            step_and_check(state, prev, msg, tag, None, outcome);
        }
        Action::Paste(s) => {
            let tag = MsgTag::Paste(s.clone());
            step_and_check(state, prev, Msg::Paste(s), tag, None, outcome);
        }
        Action::Resize(w, h) => {
            let tag = MsgTag::Resize(w, h);
            step_and_check(state, prev, Msg::Resize(w, h), tag, None, outcome);
        }
        Action::ClipboardReply(s) => {
            let target = PasteTarget::Document(state.app.active);
            let tag = MsgTag::ClipboardRead {
                text: s.clone(),
                target,
            };
            let msg = Msg::ClipboardRead { text: s, target };
            step_and_check(state, prev, msg, tag, None, outcome);
        }
        Action::DirLoaded {
            entries,
            cause,
            generation,
        } => {
            let msg = Msg::DirLoaded {
                root: PathBuf::from(FUZZ_DIR_ROOT),
                entries,
                cause,
                generation: rune_tui::generation::Generation::from_raw(u64::from(generation)),
            };
            step_and_check(state, prev, msg, MsgTag::DirLoaded, None, outcome);
        }
        Action::Highlight { version, spans } => {
            let (msg, tag) = highlight_step(state, version, &spans);
            step_and_check(state, prev, msg, tag, None, outcome);
        }
        Action::HighlightTree {
            version,
            fixture,
            base,
        } => {
            let (msg, tag) = highlight_tree_step(state, version, fixture, base);
            step_and_check(state, prev, msg, tag, None, outcome);
        }
        Action::Type(s) => {
            for ch in s.chars() {
                debug_assert!(
                    ch == '\n' || !ch.is_control(),
                    "Action::Type payload contains an undeliverable control char {ch:?}; \
                     the generator must route byte-hostile payloads through Action::Paste \
                     (is_insertable_key_char silently drops it — plan Gotcha G3)"
                );
                let (msg, tag) = key_step(
                    &state.app,
                    KeyInput {
                        code: if ch == '\n' {
                            KeyCode::Enter
                        } else {
                            KeyCode::Char(ch)
                        },
                        mods: Mods::NONE,
                    },
                );
                if step_and_check(state, prev, msg, tag, None, outcome) {
                    return;
                }
                if state.app.should_quit {
                    break;
                }
            }
        }
    }
}

fn install_diff_left(
    state: &mut State,
    prev: &mut Snapshot,
    outcome: &mut Outcome,
    seed_index: u8,
) {
    let left_content = crate::generate::diff_left_content(seed_index);
    let left_name = "fuzz-diff-left.md".to_string();
    let result = guard::catching_panic(|| {
        rune_tui::diff_view::install(
            &mut state.app,
            rune_core::codec::encode(left_content).into_owned(),
            left_name,
        );
    });
    match result {
        Ok(()) => {
            *prev = Snapshot::capture(&mut state.app, false);
        }
        Err(violation) => {
            outcome.violation = Some(violation);
            outcome.final_snapshot = Some(prev.clone());
            outcome.final_ctx = None;
        }
    }
}
