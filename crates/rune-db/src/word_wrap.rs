use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, params};

use crate::Error;
use crate::ids::DocId;

const STORED_ON: i64 = 0;
const STORED_OFF: i64 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WordWrap {
    On,
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StoredWrap {
    #[default]
    Unset,
    Chosen(WordWrap),
    Unreadable,
}

impl StoredWrap {
    pub fn chosen(self) -> Option<WordWrap> {
        match self {
            StoredWrap::Chosen(wrap) => Some(wrap),
            StoredWrap::Unset | StoredWrap::Unreadable => None,
        }
    }
}

impl WordWrap {
    fn stored(self) -> i64 {
        match self {
            WordWrap::On => STORED_ON,
            WordWrap::Off => STORED_OFF,
        }
    }

    fn from_stored(value: i64) -> Option<WordWrap> {
        match value {
            STORED_ON => Some(WordWrap::On),
            STORED_OFF => Some(WordWrap::Off),
            _ => None,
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

pub(crate) fn get(conn: &Connection, doc_id: DocId) -> Result<StoredWrap, Error> {
    let stored = conn
        .query_row(
            "SELECT word_wrap FROM documents WHERE id=?1",
            params![doc_id],
            |r| r.get::<_, Value>(0),
        )
        .optional()?;
    Ok(match stored {
        None | Some(Value::Null) => StoredWrap::Unset,
        Some(Value::Integer(value)) => {
            WordWrap::from_stored(value).map_or(StoredWrap::Unreadable, StoredWrap::Chosen)
        }
        Some(Value::Real(_) | Value::Text(_) | Value::Blob(_)) => StoredWrap::Unreadable,
    })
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
    fn a_document_never_toggled_reads_unset_and_a_choice_reads_back_per_document() {
        let mut conn = open();
        let a = document(&mut conn);
        let b = document(&mut conn);
        assert_eq!(get(&conn, a).unwrap(), StoredWrap::Unset);

        set(&conn, a, WordWrap::Off).unwrap();

        assert_eq!(get(&conn, a).unwrap(), StoredWrap::Chosen(WordWrap::Off));
        assert_eq!(get(&conn, b).unwrap(), StoredWrap::Unset);
        set(&conn, a, WordWrap::On).unwrap();
        assert_eq!(get(&conn, a).unwrap(), StoredWrap::Chosen(WordWrap::On));
    }

    #[test]
    fn setting_a_document_without_a_row_is_an_error() {
        let conn = open();
        assert!(set(&conn, DocId(999), WordWrap::Off).is_err());
    }

    #[test]
    fn a_stored_value_that_is_not_on_or_off_reads_unreadable_whatever_its_type() {
        let mut conn = open();
        let a = document(&mut conn);
        for literal in ["7", "-1", "'x'", "2.5", "X'00'"] {
            conn.execute(&format!("UPDATE documents SET word_wrap={literal}"), [])
                .unwrap();

            assert_eq!(
                get(&conn, a).unwrap(),
                StoredWrap::Unreadable,
                "word_wrap={literal}"
            );
        }
    }
}
