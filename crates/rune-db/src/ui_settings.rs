use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::Error;

pub fn set(tx: &Transaction<'_>, key: &str, value: &str) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO ui_settings(key, value) VALUES(?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub fn append(tx: &Transaction<'_>, key: &str, value: &str) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO ui_settings(key, value) VALUES(?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value=value || excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub fn consume_prefix(tx: &Transaction<'_>, key: &str, shown: &str) -> Result<(), Error> {
    tx.execute(
        "UPDATE ui_settings SET value=substr(value, length(?2) + 1) \
         WHERE key=?1 AND substr(value, 1, length(?2)) = ?2",
        params![key, shown],
    )?;
    Ok(())
}

pub fn get(conn: &Connection, key: &str) -> Result<Option<String>, Error> {
    Ok(conn
        .query_row(
            "SELECT value FROM ui_settings WHERE key=?1",
            params![key],
            |r| r.get::<_, String>(0),
        )
        .optional()?)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::test_support::open;

    fn set_committed(conn: &mut Connection, key: &str, value: &str) {
        let tx = conn.transaction().expect("tx");
        set(&tx, key, value).expect("set");
        tx.commit().expect("commit");
    }

    #[test]
    fn an_unset_key_reads_none_and_a_set_key_reads_its_latest_value() {
        let mut conn = open();
        assert_eq!(get(&conn, "k").unwrap(), None);

        set_committed(&mut conn, "k", "one");
        set_committed(&mut conn, "k", "two");
        set_committed(&mut conn, "other", "x");

        assert_eq!(get(&conn, "k").unwrap().as_deref(), Some("two"));
    }

    #[test]
    fn append_extends_the_value_and_consuming_a_shown_prefix_keeps_what_arrived_since() {
        let mut conn = open();
        let run = |conn: &mut Connection,
                   f: fn(&Transaction<'_>, &str, &str) -> Result<(), Error>,
                   v: &str| {
            let tx = conn.transaction().expect("tx");
            f(&tx, "k", v).expect("op");
            tx.commit().expect("commit");
        };
        run(&mut conn, append, "one\n");
        run(&mut conn, append, "two\n");
        run(&mut conn, consume_prefix, "one\n");
        run(&mut conn, append, "three\n");
        assert_eq!(get(&conn, "k").unwrap().as_deref(), Some("two\nthree\n"));
        run(&mut conn, consume_prefix, "never shown\n");
        assert_eq!(get(&conn, "k").unwrap().as_deref(), Some("two\nthree\n"));
    }
}
