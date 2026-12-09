use rusqlite::{Connection, Transaction, params};

use crate::Error;
use crate::ids::ExitReportId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitReport {
    pub id: ExitReportId,
    pub text: String,
}

pub fn append(tx: &Transaction<'_>, text: &str) -> Result<(), Error> {
    tx.execute("INSERT INTO exit_reports(text) VALUES(?1)", params![text])?;
    Ok(())
}

pub fn delete(tx: &Transaction<'_>, ids: &[ExitReportId]) -> Result<(), Error> {
    let mut stmt = tx.prepare("DELETE FROM exit_reports WHERE id=?1")?;
    for id in ids {
        stmt.execute(params![id])?;
    }
    Ok(())
}

pub fn list(conn: &Connection) -> Result<Vec<ExitReport>, Error> {
    let mut stmt = conn.prepare("SELECT id, text FROM exit_reports ORDER BY id")?;
    let rows = stmt.query_map([], |r| {
        Ok(ExitReport {
            id: r.get(0)?,
            text: r.get(1)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::test_support::open;

    fn run(conn: &mut Connection, f: impl FnOnce(&Transaction<'_>) -> Result<(), Error>) {
        let tx = conn.transaction().expect("tx");
        f(&tx).expect("op");
        tx.commit().expect("commit");
    }

    fn texts(conn: &Connection) -> Vec<String> {
        list(conn).unwrap().into_iter().map(|r| r.text).collect()
    }

    #[test]
    fn a_launch_deletes_only_the_reports_it_showed_even_when_a_later_exit_wrote_the_same_text() {
        let mut conn = open();
        run(&mut conn, |tx| append(tx, "a.md: not saved\n"));
        let shown: Vec<ExitReportId> = list(&conn).unwrap().iter().map(|r| r.id).collect();

        run(&mut conn, |tx| append(tx, "a.md: not saved\n"));
        run(&mut conn, |tx| delete(tx, &shown));

        assert_eq!(texts(&conn), ["a.md: not saved\n"]);
    }

    #[test]
    fn deleting_an_id_nobody_holds_changes_nothing() {
        let mut conn = open();
        run(&mut conn, |tx| append(tx, "one\n"));

        run(&mut conn, |tx| {
            delete(tx, &[ExitReportId(i64::MAX), ExitReportId(-1)])
        });

        assert_eq!(texts(&conn), ["one\n"]);
    }

    #[test]
    fn an_id_is_never_reused_after_its_report_is_deleted() {
        let mut conn = open();
        run(&mut conn, |tx| append(tx, "first\n"));
        let first = list(&conn).unwrap()[0].id;
        run(&mut conn, |tx| delete(tx, &[first]));

        run(&mut conn, |tx| append(tx, "second\n"));

        assert_ne!(list(&conn).unwrap()[0].id, first);
    }
}
