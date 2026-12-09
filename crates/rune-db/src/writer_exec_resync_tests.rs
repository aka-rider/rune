#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::collections::HashMap;
use std::time::SystemTime;

use rusqlite::Connection;

use rune_core::buffer::AppliedEdit;
use rune_core::undo::Step;

use super::*;
use crate::failure::{DbFailure, FailureKind};
use crate::ids::Seq;
use crate::test_support::{insert_test_document, open};
use crate::writer_exec::{AppendEditArgs, append_edit};

struct Journal {
    conn: Connection,
    undo_state: HashMap<BindingToken, DocUndoState>,
    session_id: SessionId,
    doc_id: DocId,
}

fn journal() -> Journal {
    let mut conn = open();
    let session_id = crate::session::establish_session(&conn, SystemTime::now()).unwrap();
    let tx = conn.transaction().unwrap();
    let doc_id = insert_test_document(&tx);
    tx.commit().unwrap();
    Journal {
        conn,
        undo_state: HashMap::new(),
        session_id,
        doc_id,
    }
}

impl Journal {
    fn type_at_end(&mut self, token: BindingToken, text: &str) -> Result<OpOutcome, Error> {
        let at = self.durable().len();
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
                        insert: text.to_string(),
                    }],
                    ..Step::default()
                },
                token,
                token_origin: TokenOrigin::at(Seq(0)),
            },
        )
    }

    fn resync(&mut self, token: BindingToken, content: &str) -> Result<OpOutcome, Error> {
        resync(
            &mut self.conn,
            &mut self.undo_state,
            ResyncArgs {
                session_id: self.session_id,
                now: SystemTime::now(),
                doc_id: self.doc_id,
                content: content.to_string(),
                token,
                token_origin: TokenOrigin::at(Seq(0)),
            },
        )
    }

    fn durable(&self) -> String {
        crate::snapshot::recover_document(&self.conn, self.session_id, self.doc_id)
            .unwrap()
            .content
    }

    fn fail_every_insert(&self) {
        self.conn
            .execute_batch(
                "CREATE TRIGGER fault BEFORE INSERT ON events \
                 BEGIN SELECT RAISE(ABORT, 'injected'); END",
            )
            .unwrap();
    }

    fn heal(&self) {
        self.conn.execute_batch("DROP TRIGGER fault").unwrap();
    }
}

#[test]
fn a_failed_append_makes_its_token_refuse_every_later_write() {
    let mut journal = journal();
    let token = BindingToken::next();
    journal.type_at_end(token, "ab").unwrap();

    journal.fail_every_insert();
    journal.type_at_end(token, "c").unwrap_err();
    journal.heal();
    let refused = journal.type_at_end(token, "d").unwrap_err();

    assert_eq!(DbFailure::from(&refused).kind, FailureKind::Rejected);
    assert_eq!(journal.durable(), "ab");
}

#[test]
fn a_fresh_token_resyncs_a_journal_a_failed_append_left_behind() {
    let mut journal = journal();
    let first = BindingToken::next();
    journal.type_at_end(first, "ab").unwrap();
    journal.fail_every_insert();
    journal.type_at_end(first, "c").unwrap_err();
    journal.heal();

    let second = BindingToken::next();
    journal.resync(second, "abcd").unwrap();

    assert_eq!(journal.durable(), "abcd");
    journal.type_at_end(second, "e").unwrap();
    assert_eq!(journal.durable(), "abcde");
}

#[test]
fn a_resync_to_what_the_journal_already_holds_still_lands_its_bridge_row() {
    let mut journal = journal();
    journal.type_at_end(BindingToken::next(), "ab").unwrap();

    let outcome = journal.resync(BindingToken::next(), "ab").unwrap();

    assert!(
        matches!(outcome, OpOutcome::Appended { seq: Seq(2), .. }),
        "{outcome:?}"
    );
    assert_eq!(journal.durable(), "ab");
}

#[test]
fn a_resync_to_nothing_empties_the_journal_reconstruction() {
    let mut journal = journal();
    journal.type_at_end(BindingToken::next(), "ab").unwrap();

    journal.resync(BindingToken::next(), "").unwrap();

    assert_eq!(journal.durable(), "");
}

#[test]
fn a_failed_resync_poisons_its_own_token() {
    let mut journal = journal();
    let token = BindingToken::next();
    journal.fail_every_insert();
    journal.resync(token, "x").unwrap_err();
    journal.heal();

    journal.resync(token, "x").unwrap_err();

    journal.resync(BindingToken::next(), "x").unwrap();
    assert_eq!(journal.durable(), "x");
}
