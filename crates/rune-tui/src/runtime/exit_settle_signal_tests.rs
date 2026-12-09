use super::*;

fn quit_while_a_save_hangs(
    session: &mut Session,
    before_quit: &[QuitSignal],
    while_waiting: &[QuitSignal],
) -> (usize, Vec<String>) {
    session.type_x();
    session.start_save();
    let publish = session.prepare_ack_publish();
    let (gate, gated) = mpsc::channel::<()>();
    let (tx, rx) = crate::runtime::loop_channel(None);
    session.bridge.attach(tx.clone());
    let saves = PublishThreads::default();
    saves.spawn(
        Cmd::save(move || {
            gated.recv().ok()?;
            publish.run()
        }),
        tx.clone(),
    );
    for signal in before_quit {
        app::update(
            &mut session.app,
            Msg::Signal(*signal),
            &mut Effects::default(),
        );
    }
    let mut waits = 0;
    let mut pending = while_waiting.iter();
    let mut gate = Some(gate);
    let errors = session.quit((tx.clone(), rx), &saves, &mut |app| {
        if crate::messages::newest_text(app)
            .is_some_and(|text| text.starts_with("quitting \u{2014} waiting"))
        {
            waits += 1;
            match pending.next() {
                Some(signal) => assert_eq!(tx.send(Msg::Signal(*signal)), Delivery::Queued),
                None => {
                    if let Some(gate) = gate.take() {
                        gate.send(()).expect("release the save");
                    }
                }
            }
        }
    });
    (waits, errors)
}

fn assert_forced_exit_names_the_save(errors: &[String]) {
    assert!(
        errors
            .iter()
            .any(|line| line.ends_with("doc.md: the save did not finish before quit")),
        "{errors:?}"
    );
    assert!(
        errors.iter().any(|line| line.starts_with("forced exit")),
        "{errors:?}"
    );
}

#[test]
fn a_second_terminate_while_waiting_forces_the_exit_and_names_the_unfinished_save() {
    let mut session = session_on_hello();

    let (waits, errors) = quit_while_a_save_hangs(
        &mut session,
        &[],
        &[QuitSignal::Terminate, QuitSignal::Terminate],
    );

    assert_eq!(
        waits, 2,
        "the first terminate keeps waiting, the second one ends the wait"
    );
    assert_forced_exit_names_the_save(&errors);
    assert_eq!(session.file(), b"hello");
}

#[test]
fn a_terminate_that_began_the_quit_makes_the_next_terminate_a_forced_exit() {
    let mut session = session_on_hello();

    let (waits, errors) = quit_while_a_save_hangs(
        &mut session,
        &[QuitSignal::Terminate],
        &[QuitSignal::Terminate],
    );

    assert_eq!(waits, 1);
    assert_forced_exit_names_the_save(&errors);
}

#[test]
fn a_hangup_followed_by_a_terminate_keeps_waiting_for_the_save() {
    let mut session = session_on_hello();

    let (waits, errors) = quit_while_a_save_hangs(
        &mut session,
        &[],
        &[QuitSignal::Hangup, QuitSignal::Terminate],
    );

    assert!(waits >= 3, "the wait outlived both signals: {waits}");
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(session.file(), b"Xhello");
}

#[test]
fn hangups_after_a_key_quit_never_force_the_exit() {
    let mut session = session_on_hello();

    let (waits, errors) =
        quit_while_a_save_hangs(&mut session, &[], &[QuitSignal::Hangup, QuitSignal::Hangup]);

    assert!(waits >= 3, "the wait outlived both signals: {waits}");
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(session.file(), b"Xhello");
}

#[test]
fn a_journal_write_that_fails_behind_the_forcing_terminate_is_still_healed() {
    let mut session = session_on_hello();
    session.type_x();
    let write = session
        .app
        .db_ops
        .iter()
        .find(|(_, op)| op.write_token.is_some())
        .map(|(id, _)| *id)
        .expect("typing enqueues a journal write");
    app::update(
        &mut session.app,
        Msg::Signal(QuitSignal::Terminate),
        &mut Effects::default(),
    );
    let (tx, rx) = crate::runtime::loop_channel(None);
    assert_eq!(
        tx.send(Msg::Signal(QuitSignal::Terminate)),
        Delivery::Queued
    );
    assert_eq!(
        tx.send(Msg::Db(rune_db::DbEvent::Err {
            id: write,
            error: rune_db::DbFailure::new(rune_db::FailureKind::Busy, "database is busy"),
        })),
        Delivery::Queued
    );

    let errors = session.quit((tx, rx), &PublishThreads::default(), &mut |_| {});

    assert!(
        errors.iter().any(|line| line.starts_with("forced exit")),
        "{errors:?}"
    );
    assert!(crate::db_enqueue::documents_with_lagging_journal(&session.app).is_empty());
}
