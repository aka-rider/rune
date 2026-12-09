#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::collections::HashMap;
use std::time::SystemTime;

use rusqlite::params;

use rune_core::buffer::AppliedEdit;
use rune_core::undo::{Step, UNDO_WINDOW};

use super::*;
use crate::test_support::{insert_test_document, open};

const WINDOW: i64 = UNDO_WINDOW as i64;

struct Session {
    conn: Connection,
    undo_state: HashMap<BindingToken, DocUndoState>,
    session_id: SessionId,
    doc_id: DocId,
    token: BindingToken,
    typed: String,
}

fn session() -> Session {
    let mut conn = open();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).unwrap();
    let tx = conn.transaction().unwrap();
    let doc_id = insert_test_document(&tx);
    tx.commit().unwrap();
    Session {
        conn,
        undo_state: HashMap::new(),
        session_id,
        doc_id,
        token: BindingToken::next(),
        typed: String::new(),
    }
}

impl Session {
    fn type_chars(&mut self, count: i64) {
        for n in 0..count {
            let at = self.typed.len();
            let ch = char::from(b'a' + u8::try_from(n % 26).unwrap()).to_string();
            append_edit(
                &mut self.conn,
                &mut self.undo_state,
                AppendEditArgs {
                    session_id: self.session_id,
                    now: SystemTime::now(),
                    doc_id: self.doc_id,
                    step: Step {
                        edits: vec![AppliedEdit {
                            start: at,
                            end: at,
                            deleted: String::new(),
                            insert: ch.clone(),
                        }],
                        ..Step::default()
                    },
                    token: self.token,
                    token_origin: TokenOrigin::at(Seq(0)),
                },
            )
            .expect("append");
            self.typed.push_str(&ch);
        }
    }

    fn undo_to(&mut self, local_pos: i64) -> Result<OpOutcome, Error> {
        move_undo_pos(
            &mut self.conn,
            &mut self.undo_state,
            self.session_id,
            self.doc_id,
            self.token,
            TokenOrigin::at(Seq(0)),
            local_pos,
        )
    }

    fn rows(&self, table: &str) -> i64 {
        self.conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE doc_id=?1 AND session_id=?2"),
                params![self.doc_id, self.session_id],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn recovered(&self) -> String {
        crate::snapshot::recover_document(&self.conn, self.session_id, self.doc_id)
            .unwrap()
            .content
    }
}

#[test]
fn a_long_session_keeps_its_journal_within_two_windows_and_recovers_every_char() {
    let mut s = session();

    s.type_chars(5 * WINDOW + 7);

    assert!(s.rows("events") <= 2 * WINDOW, "got {}", s.rows("events"));
    assert!(s.rows("snapshots") <= 1, "got {}", s.rows("snapshots"));
    assert_eq!(s.recovered(), s.typed);
}

#[test]
fn a_session_one_step_short_of_two_windows_deletes_nothing() {
    let mut s = session();

    s.type_chars(2 * WINDOW - 1);

    assert_eq!(s.rows("events"), 2 * WINDOW - 1);
    assert_eq!(s.rows("snapshots"), 0);
}

#[test]
fn undo_after_a_long_session_reaches_the_window_floor_and_recovers_its_text() {
    let mut s = session();
    let total = 3 * WINDOW + 5;
    s.type_chars(total);

    s.undo_to(total - WINDOW).expect("the oldest kept position");

    let floor_len = usize::try_from(total - WINDOW).unwrap();
    assert_eq!(s.recovered(), s.typed[..floor_len]);
}

#[test]
fn undo_below_the_window_floor_is_refused() {
    let mut s = session();
    let total = WINDOW + 1;
    s.type_chars(total);

    let refused = s.undo_to(0);

    assert!(refused.is_err(), "position 0 was forgotten");
}

#[test]
fn reading_the_lineage_of_a_long_session_replays_at_most_two_windows_of_rows() {
    let mut s = session();
    s.type_chars(4 * WINDOW);

    let rows = s.rows("events");
    let tx = s.conn.transaction().unwrap();
    let replay = crate::history::replay(&tx, s.session_id, s.doc_id, &s.typed).unwrap();

    assert!(rows <= 2 * WINDOW, "got {rows}");
    assert_eq!(replay.loss, None);
    assert_eq!(replay.lineage.done.len(), usize::from(UNDO_WINDOW));
}
