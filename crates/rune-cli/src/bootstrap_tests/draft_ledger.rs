use std::io::Write;

use super::harness::Launch;
use super::*;

const WORDS: &str = "words kept in the file";
const FRESH: &str = "/fresh.md";
const NEW: &str = "/vault/new.md";
const REAPPEAR_WARNING: &str = "may reappear as an Untitled draft";
const FILE_CHANGED_WARNING: &str = "changed on disk after a draft was saved to it";
const TORN_ENTRY: &[u8] = b"{\"row\":7,\"pa";

fn ledger_path(run: &Launch) -> PathBuf {
    let mut path = run.db_path().into_os_string();
    path.push("-draft-ledger");
    PathBuf::from(path)
}

fn append_to_ledger(run: &Launch, bytes: &[u8]) {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(ledger_path(run))
        .and_then(|mut file| file.write_all(bytes))
        .expect("append to the ledger");
}

fn ledger_text(run: &Launch) -> String {
    std::fs::read_to_string(ledger_path(run)).expect("read the ledger")
}

fn ledger_blobs(run: &Launch) -> Vec<PathBuf> {
    let mut dir = ledger_path(run).into_os_string();
    dir.push(".blobs");
    match std::fs::read_dir(dir) {
        Ok(entries) => entries.map(|e| e.expect("list a blob").path()).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => panic!("list the ledger blobs: {e}"),
    }
}

fn offers_the_words_as_a_draft(run: &mut Launch) -> bool {
    run.texts().iter().any(|text| text.contains(WORDS))
}

fn bare_draft_after_the_store_died(label: &str) -> (ScratchHome, Arc<Mem>, Launch) {
    let home = ScratchHome::new(label);
    let mem = Arc::new(Mem::new());
    let mut run = Launch::bare_on(&home.0, mem.clone());
    run.type_text(WORDS);
    run.kill_store();
    (home, mem, run)
}

fn name_it_fresh(run: &mut Launch, mem: &Mem) {
    run.name_draft("fresh");
    assert_eq!(
        mem.read(Path::new(FRESH)).expect("the draft was created"),
        WORDS.as_bytes()
    );
}

fn named_draft_after_the_store_died(label: &str) -> (ScratchHome, Arc<Mem>, Launch) {
    let home = ScratchHome::new(label);
    let mem = Arc::new(Mem::new());
    let mut run = Launch::named(&home.0, mem.clone(), NEW);
    run.type_text(WORDS);
    run.kill_store();
    (home, mem, run)
}

#[test]
fn a_draft_named_while_the_store_is_healthy_does_not_return() {
    let home = ScratchHome::new("ledger-healthy");
    let mem = Arc::new(Mem::new());
    let mut run = Launch::bare_on(&home.0, mem.clone());
    run.type_text(WORDS);

    name_it_fresh(&mut run, &mem);
    run.relaunch();

    assert!(!offers_the_words_as_a_draft(&mut run));
}

#[test]
fn a_draft_named_while_the_store_is_dead_does_not_return_as_untitled() {
    let (_home, mem, mut run) = bare_draft_after_the_store_died("ledger-named");

    name_it_fresh(&mut run, &mem);
    assert!(!run.message_log().contains(REAPPEAR_WARNING));
    run.relaunch();

    assert!(!offers_the_words_as_a_draft(&mut run));
    assert_eq!(mem.read(Path::new(FRESH)).unwrap(), WORDS.as_bytes());
    assert_eq!(ledger_text(&run), "", "a settled entry is cleared");
    assert_eq!(
        ledger_blobs(&run),
        Vec::<PathBuf>::new(),
        "a settled entry's copy is deleted"
    );
}

#[test]
fn a_named_draft_saved_while_the_store_is_dead_does_not_return_as_untitled() {
    let (_home, mem, mut run) = named_draft_after_the_store_died("ledger-save");

    run.save_and_settle();
    assert_eq!(mem.read(Path::new(NEW)).unwrap(), WORDS.as_bytes());
    run.relaunch_bare();

    assert!(!offers_the_words_as_a_draft(&mut run));
}

#[test]
fn a_named_draft_renamed_while_the_store_is_dead_does_not_return_as_untitled() {
    let (_home, mem, mut run) = named_draft_after_the_store_died("ledger-rename");
    run.save_and_settle();

    run.name_draft("2");
    assert_eq!(
        mem.read(Path::new("/vault/new2.md")).unwrap(),
        WORDS.as_bytes()
    );
    run.relaunch_bare();

    assert!(!offers_the_words_as_a_draft(&mut run));
}

fn untitled_texts(run: &mut Launch) -> Vec<String> {
    let app = run.app();
    app.documents
        .values()
        .filter(|doc| doc.path().is_none())
        .map(|doc| doc.buffer().content().to_string())
        .collect()
}

fn tab_at(run: &mut Launch, path: &str) -> Option<(String, bool)> {
    let app = run.app();
    app.documents
        .values()
        .find(|doc| doc.path() == Some(Path::new(path)))
        .map(|doc| (doc.buffer().content().to_string(), doc.is_dirty()))
}

fn assert_handed_to_its_file(run: &mut Launch, text: &str) {
    run.settle();
    assert_eq!(
        tab_at(run, FRESH),
        Some((text.to_string(), true)),
        "the row's words come back as the file's unsaved changes"
    );
    let untitled = untitled_texts(run);
    assert!(
        !untitled.iter().any(|t| t.contains(WORDS)),
        "never as an Untitled draft: {untitled:?}"
    );
}

#[test]
fn a_draft_unchanged_since_naming_takes_the_other_program_s_version() {
    let (_home, mem, mut run) = bare_draft_after_the_store_died("ledger-file-changed");
    name_it_fresh(&mut run, &mem);

    mem.save_atomic(Path::new(FRESH), b"rewritten elsewhere")
        .expect("another program rewrites the file");
    run.relaunch();
    run.settle();

    assert_eq!(
        tab_at(&mut run, FRESH).map(|(text, _)| text),
        Some("rewritten elsewhere".to_string())
    );
    assert!(!untitled_texts(&mut run).iter().any(|t| t.contains(WORDS)));
}

#[test]
fn a_draft_typed_into_after_the_store_died_returns_as_that_file_s_unsaved_changes() {
    let (_home, mem, mut run) = bare_draft_after_the_store_died("ledger-stale-row");
    run.type_text("!");

    run.name_draft("fresh");
    assert!(mem.read(Path::new(FRESH)).is_ok());
    run.relaunch();

    assert_handed_to_its_file(&mut run, WORDS);
    assert!(!run.message_log().contains(FILE_CHANGED_WARNING));
}

#[test]
fn a_draft_whose_row_changed_after_the_ledger_entry_returns_as_that_file_s_unsaved_changes() {
    let (_home, mem, mut run) = bare_draft_after_the_store_died("ledger-row-changed");
    name_it_fresh(&mut run, &mem);

    append_to_the_newest_draft_row(&run, "!");
    run.relaunch();

    assert_handed_to_its_file(&mut run, &format!("{WORDS}!"));
}

#[test]
fn a_handed_over_draft_does_not_return_at_the_launch_after() {
    let (_home, mem, mut run) = bare_draft_after_the_store_died("ledger-handed-over");
    name_it_fresh(&mut run, &mem);
    append_to_the_newest_draft_row(&run, "!");
    run.relaunch();
    run.settle();

    run.relaunch_bare();

    assert!(!offers_the_words_as_a_draft(&mut run));
    assert_eq!(ledger_text(&run), "", "a handed-over entry is cleared");
    assert_eq!(
        ledger_blobs(&run),
        Vec::<PathBuf>::new(),
        "a handed-over entry's copy is deleted"
    );
}

fn append_to_the_newest_draft_row(run: &Launch, tail: &str) {
    append_to_the_newest_draft_row_after(run, WORDS, tail);
}

fn append_to_the_newest_draft_row_after(run: &Launch, text: &str, tail: &str) {
    let mut conn =
        rune_db::open_raw_connection_at_path_for_test(&run.db_path()).expect("open db file");
    let tx = conn.transaction().expect("begin");
    let (doc_id, session_id): (i64, i64) = tx
        .query_row(
            "SELECT doc_id, session_id FROM events ORDER BY seq DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("the draft row has history");
    let step = rune_core::undo::Step {
        edits: vec![rune_core::buffer::AppliedEdit {
            start: text.len(),
            end: text.len(),
            deleted: String::new(),
            insert: tail.to_string(),
        }],
        ..rune_core::undo::Step::default()
    };
    rune_db::append_edit(
        &tx,
        rune_db::SessionId(session_id),
        std::time::SystemTime::now(),
        rune_db::DocId(doc_id),
        &step,
    )
    .expect("append an edit to the row");
    tx.commit().expect("commit");
}

#[test]
fn a_ledger_cut_short_by_a_crash_still_settles_its_whole_entries() {
    let (_home, mem, mut run) = bare_draft_after_the_store_died("ledger-torn-tail");
    name_it_fresh(&mut run, &mem);

    append_to_ledger(&run, TORN_ENTRY);
    run.relaunch();

    assert!(!offers_the_words_as_a_draft(&mut run));
    assert!(run.message_log().contains("cut short by a crash"));
    assert_eq!(ledger_text(&run), "");
}

#[test]
fn an_entry_written_after_a_torn_one_still_settles() {
    let (_home, mem, mut run) = bare_draft_after_the_store_died("ledger-torn-head");
    append_to_ledger(&run, TORN_ENTRY);

    name_it_fresh(&mut run, &mem);
    run.relaunch();

    assert!(!offers_the_words_as_a_draft(&mut run));
    assert!(run.message_log().contains("unreadable entry"));
}

#[test]
fn a_ledger_that_cannot_be_written_warns_that_the_draft_may_return() {
    let (_home, mem, mut run) = bare_draft_after_the_store_died("ledger-unwritable");
    std::fs::create_dir(ledger_path(&run)).expect("block the ledger with a directory");

    name_it_fresh(&mut run, &mem);

    let log = run.message_log();
    assert!(log.contains(REAPPEAR_WARNING), "{log}");
}

#[test]
fn a_draft_whose_row_was_never_acked_leaves_nothing_behind() {
    let home = ScratchHome::new("ledger-unacked");
    let mem = Arc::new(Mem::new());
    let mut run = Launch::bare_on(&home.0, mem.clone());
    run.open_draft_while_the_store_dies();
    run.type_text(WORDS);

    name_it_fresh(&mut run, &mem);
    run.relaunch();

    assert!(!offers_the_words_as_a_draft(&mut run));
}

#[test]
fn naming_a_draft_leaves_the_ledger_write_to_a_background_command() {
    let (_home, _mem, mut run) = bare_draft_after_the_store_died("ledger-off-thread");

    let held = run.name_draft_holding("fresh", Some(rune_tui::runtime::CmdKind::DraftLedger));
    let written_by_the_update = ledger_path(&run).exists();
    for cmd in held {
        if let Some(reply) = cmd.run() {
            run.send(reply);
        }
    }

    assert!(!written_by_the_update);
    assert!(ledger_text(&run).contains("fresh.md"));
}

#[test]
fn a_ledger_rewrite_that_fails_keeps_every_entry() {
    let (_home, mem, mut run) = bare_draft_after_the_store_died("ledger-rewrite-fails");
    name_it_fresh(&mut run, &mem);
    let before = ledger_text(&run);
    let mut rewrite = run.db_path().into_os_string();
    rewrite.push("-draft-ledger.rewrite");
    std::fs::create_dir(&rewrite).expect("block the rewrite with a directory");

    run.relaunch();

    assert_eq!(ledger_text(&run), before);
    assert!(run.message_log().contains("could not be settled"));
}

const BASE: &str = "one\ntwo\nthree\n";
const THEIRS: &str = "ONE\ntwo\nthree\n";
const SAVED_COPY_NOTICE: &str = "copy rune saved to /fresh.md";

fn draft_and_file_both_changed_after_naming(label: &str) -> (ScratchHome, Arc<Mem>, Launch) {
    draft_and_file_both_changed_after_naming_with(label, BASE, "four\n")
}

fn draft_and_file_both_changed_after_naming_with(
    label: &str,
    row_text_before: &str,
    row_insert: &str,
) -> (ScratchHome, Arc<Mem>, Launch) {
    let home = ScratchHome::new(label);
    let mem = Arc::new(Mem::new());
    let mut run = Launch::bare_on(&home.0, mem.clone());
    run.type_text(BASE);
    run.kill_store();
    run.name_draft("fresh");
    assert_eq!(mem.read(Path::new(FRESH)).unwrap(), BASE.as_bytes());
    append_to_the_newest_draft_row_after(&run, row_text_before, row_insert);
    mem.save_atomic(Path::new(FRESH), THEIRS.as_bytes())
        .expect("another program rewrites the file");
    (home, mem, run)
}

#[test]
fn a_draft_whose_file_changed_merges_with_the_other_program_s_change() {
    let (_home, _mem, mut run) = draft_and_file_both_changed_after_naming("ledger-merge");
    assert_eq!(ledger_blobs(&run).len(), 1, "the saved copy is kept");

    run.relaunch();
    run.settle();

    assert_eq!(
        tab_at(&mut run, FRESH),
        Some((format!("{THEIRS}four\n"), true))
    );
}

fn assert_falls_back_to_unsaved_changes(run: &mut Launch) {
    run.relaunch();
    run.settle();

    assert_eq!(tab_at(run, FRESH), Some((format!("{BASE}four\n"), true)));
    let log = run.message_log();
    assert!(log.contains(FILE_CHANGED_WARNING), "{log}");
    assert!(log.contains(SAVED_COPY_NOTICE), "{log}");
}

#[test]
fn a_missing_saved_copy_falls_back_to_unsaved_changes() {
    let (_home, _mem, mut run) = draft_and_file_both_changed_after_naming("ledger-copy-missing");
    let blobs = ledger_blobs(&run);
    assert_eq!(blobs.len(), 1);
    for blob in blobs {
        std::fs::remove_file(blob).expect("delete the saved copy");
    }

    assert_falls_back_to_unsaved_changes(&mut run);
}

#[test]
fn a_damaged_saved_copy_falls_back_to_unsaved_changes() {
    let (_home, _mem, mut run) = draft_and_file_both_changed_after_naming("ledger-copy-damaged");
    let blobs = ledger_blobs(&run);
    assert_eq!(blobs.len(), 1);
    for blob in blobs {
        std::fs::write(blob, "lizard").expect("damage the saved copy");
    }

    assert_falls_back_to_unsaved_changes(&mut run);
}

#[test]
fn a_draft_and_its_file_editing_the_same_line_open_a_merge_that_keeps_both() {
    let (_home, _mem, mut run) =
        draft_and_file_both_changed_after_naming_with("ledger-conflict", "one", " more");

    run.relaunch();
    run.settle();

    let app = run.app();
    let rune_tui::merge::MergeState::Active { session, .. } = &app.merge else {
        panic!("the merge is open");
    };
    let conflicts: Vec<_> = session
        .conflicts
        .iter()
        .map(|block| (block.conflict.ours.as_str(), block.conflict.theirs.as_str()))
        .collect();
    assert_eq!(conflicts, [("one more\n", "ONE\n")]);
    assert!(
        session.theirs_text.contains("ONE\n"),
        "the other program's words stay"
    );
    assert_eq!(
        tab_at(&mut run, FRESH),
        Some(("one more\ntwo\nthree\n".to_string(), true)),
        "the draft's words stay"
    );
}
