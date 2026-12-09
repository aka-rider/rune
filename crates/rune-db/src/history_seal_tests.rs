use super::*;

#[test]
fn a_sealed_step_reads_back_sealed_and_a_row_without_the_marker_reads_unsealed() {
    let mut f = fixture("hi");
    f.conn
        .execute(
            "INSERT INTO events(doc_id, session_id, edits, cursors_before, cursors_after, kind, at) \
             VALUES (?1, ?2, ?3, '[]', '[]', 'Insert', 'x')",
            params![f.doc, f.session, r#"[{"Start":2,"End":2,"Deleted":"","Insert":"a"}]"#],
        )
        .expect("seed a row written before the seal marker existed");
    let tx = f.conn.transaction().expect("tx");
    append_edit(
        &tx,
        f.session,
        SystemTime::now(),
        f.doc,
        &Step {
            edits: vec![insert(3, "b")],
            kind: EditKind::Insert,
            seals_before: true,
            ..Step::default()
        },
    )
    .expect("append a sealed step");
    tx.commit().expect("commit");

    let (lineage, loss) = f.read("hiab");

    assert_eq!(loss, None);
    let seals: Vec<bool> = lineage.done.iter().map(|s| s.step.seals_before).collect();
    assert_eq!(seals, [false, true]);
}
