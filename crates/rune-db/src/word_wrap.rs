use rusqlite::{Connection, OptionalExtension, params};

use crate::Error;
use crate::ids::DocId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WordWrap {
    On,
    Off,
}

impl WordWrap {
    fn stored(self) -> i64 {
        match self {
            WordWrap::On => 0,
            WordWrap::Off => 1,
        }
    }

    fn from_stored(value: i64) -> Result<WordWrap, Error> {
        match value {
            0 => Ok(WordWrap::On),
            1 => Ok(WordWrap::Off),
            other => Err(Error::Invalid(format!(
                "stored word wrap {other} is neither 0 (on) nor 1 (off)"
            ))),
        }
    }
}

pub(crate) fn set(conn: &Connection, doc_id: DocId, wrap: WordWrap) -> Result<(), Error> {
    let changed = conn.execute(
        "UPDATE documents SET word_wrap=?1 WHERE id=?2",
        params![wrap.stored(), doc_id],
    )?;
    if changed == 0 {
        return Err(Error::Invalid(format!(
            "word wrap not stored: document {} has no row",
            doc_id.0
        )));
    }
    Ok(())
}

pub(crate) fn get(conn: &Connection, doc_id: DocId) -> Result<Option<WordWrap>, Error> {
    let stored = conn
        .query_row(
            "SELECT word_wrap FROM documents WHERE id=?1",
            params![doc_id],
            |r| r.get::<_, Option<i64>>(0),
        )
        .optional()?
        .flatten();
    stored.map(WordWrap::from_stored).transpose()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::test_support::{insert_test_document, open};

    fn document(conn: &mut Connection) -> DocId {
        let tx = conn.transaction().expect("tx");
        let id = insert_test_document(&tx);
        tx.commit().expect("commit");
        id
    }

    #[test]
    fn a_document_never_toggled_reads_none_and_a_choice_reads_back_per_document() {
        let mut conn = open();
        let a = document(&mut conn);
        let b = document(&mut conn);
        assert_eq!(get(&conn, a).unwrap(), None);

        set(&conn, a, WordWrap::Off).unwrap();

        assert_eq!(get(&conn, a).unwrap(), Some(WordWrap::Off));
        assert_eq!(get(&conn, b).unwrap(), None);
        set(&conn, a, WordWrap::On).unwrap();
        assert_eq!(get(&conn, a).unwrap(), Some(WordWrap::On));
    }

    #[test]
    fn setting_a_document_without_a_row_is_an_error() {
        let conn = open();
        assert!(set(&conn, DocId(999), WordWrap::Off).is_err());
    }

    #[test]
    fn a_stored_value_that_is_neither_on_nor_off_is_an_error_not_a_default() {
        let mut conn = open();
        let a = document(&mut conn);
        conn.execute("UPDATE documents SET word_wrap=7", [])
            .unwrap();

        assert!(get(&conn, a).is_err());
    }
}
