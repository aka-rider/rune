use std::io;

use std::thread;

use crate::app::{self, App};
use crate::keymap;
use crate::term::Screen;

use super::bootstrap;
use super::exit_settle;
use super::pool::{Pool, run_and_reply};
use super::transmit_queue;
use super::{
    Cmd, CmdKind, Delivery, Effects, LoopRx, LoopTx, Msg, PublishThreads, Pumped, Sink, discharge,
};

pub fn run(app: &mut App) -> io::Result<()> {
    let bootstrap::Bootstrap {
        mut sink,
        tx,
        rx,
        publish_threads,
    } = match bootstrap::bootstrap(app) {
        Ok(started) => started,
        Err(e) => return Err(with_report_failure(e, report_startup_problems(app))),
    };

    if sink.transmits.is_pending() {
        tx.send(Msg::PumpGraphics);
    }

    let mut fatal: io::Result<()> = Ok(());
    let mut posts_on_screen = crate::messages::posts(app);

    while let Some(batch) = drain_batch(&rx) {
        match turn(app, batch, &mut sink, &tx, &publish_threads) {
            Ok(Turn::Continue) => posts_on_screen = crate::messages::posts(app),
            Ok(Turn::Quit) => break,
            Err(e) => {
                fatal = Err(e);
                break;
            }
        }
    }

    let flushed = sink
        .transmits
        .flush_escapes_abandoning_images(|bytes| sink.guard.write_raw(bytes));
    let mut draw_failed: io::Result<()> = Ok(());
    let errors = exit_settle::settle_exit(
        app,
        rx,
        &tx,
        &publish_threads,
        posts_on_screen,
        &mut |app| {
            if draw_failed.is_err() {
                return;
            }
            sink.redraw_before_draw();
            app.sync_view();
            draw_failed = sink.guard.draw(|frame| crate::render::draw(app, frame));
        },
    );

    drop(sink);
    let reported = errors
        .iter()
        .try_for_each(|text| exit_settle::stderr_report(text));

    let losses = tx.losses();
    let kept_every_report = if losses.is_empty() {
        Ok(())
    } else {
        Err(io::Error::other(losses.join("; ")))
    };
    fatal
        .and(flushed)
        .and(draw_failed)
        .and(reported)
        .and(kept_every_report)
}

fn report_startup_problems(app: &App) -> io::Result<()> {
    crate::messages::problems(app)
        .into_iter()
        .try_for_each(exit_settle::stderr_report)
}

fn with_report_failure(failure: io::Error, reported: io::Result<()>) -> io::Error {
    match reported {
        Ok(()) => failure,
        Err(report_error) => io::Error::new(
            failure.kind(),
            format!(
                "{failure}; the startup problems could not be written to stderr: {report_error}"
            ),
        ),
    }
}

pub const MAX_TURN_BATCH: usize = 256;

pub fn drain_batch(rx: &LoopRx) -> Option<Vec<Msg>> {
    let first = rx.recv().ok()?;
    let mut batch = vec![first];
    while batch.len() < MAX_TURN_BATCH {
        match rx.try_recv() {
            Ok(msg) => batch.push(msg),
            Err(_) => break,
        }
    }
    Some(batch)
}

pub(super) enum Turn {
    Continue,
    Quit,
}

pub(super) fn turn<S: Screen>(
    app: &mut App,
    batch: Vec<Msg>,
    sink: &mut Sink<S>,
    tx: &LoopTx,
    publish_threads: &PublishThreads,
) -> io::Result<Turn> {
    let mut first_failure = Ok(());
    for msg in batch {
        let applied = apply(app, msg, sink, tx, publish_threads);
        first_failure = first_failure.and(applied);
    }
    first_failure?;

    if app.should_quit {
        return Ok(Turn::Quit);
    }

    let pumped = sink.transmits.pump(
        transmit_queue::DRAIN_BUDGET_BYTES,
        |bytes| sink.guard.write_raw(bytes),
        || {
            tx.send(Msg::PumpGraphics);
        },
    )?;
    if pumped == Pumped::StillOwing {
        return Ok(Turn::Continue);
    }

    sink.redraw_before_draw();
    app.sync_view();
    sink.guard.draw(|frame| crate::render::draw(app, frame))?;
    Ok(Turn::Continue)
}

pub(super) fn apply<S: Screen>(
    app: &mut App,
    msg: Msg,
    sink: &mut Sink<S>,
    tx: &LoopTx,
    publish_threads: &PublishThreads,
) -> io::Result<()> {
    publish_threads.observe(&msg);
    let is_resize = matches!(msg, Msg::Resize(_, _));
    let mut effects = Effects::default();
    app::update(app, msg, &mut effects);
    let discharged = discharge(&mut effects, sink, tx, publish_threads);
    if is_resize {
        crate::graphics::redetect(app, &mut sink.guard);
    }
    discharged
}

pub(super) fn spawn_cmd(cmd: Cmd, tx: LoopTx, publish_threads: &PublishThreads, pool: &Pool) {
    if cmd.kind().must_finish_before_exit() {
        publish_threads.spawn(cmd, tx);
    } else if cmd.kind() == CmdKind::OpenExternal {
        thread::spawn(move || run_and_reply(cmd, &tx));
    } else {
        pool.submit(cmd);
    }
}

pub(super) fn spawn_input_reader(events: termina::EventReader, tx: LoopTx) {
    thread::spawn(move || {
        loop {
            match events.read(|_| true) {
                Ok(event) => {
                    if let Some(msg) = translate_event(event)
                        && tx.send(msg) != Delivery::Queued
                    {
                        return;
                    }
                }
                Err(e) => {
                    tx.send(Msg::Posted {
                        severity: crate::messages::Severity::Error,
                        text: format!("input stream ended: {e}"),
                    });
                    tx.send(Msg::Quit);
                    return;
                }
            }
        }
    });
}

fn translate_event(event: termina::Event) -> Option<Msg> {
    use termina::escape::csi::{Csi, Keyboard};

    match event {
        termina::Event::Key(key) => match keymap::from_termina(key) {
            Ok(input) => input.map(Msg::Key),
            Err(keymap::UnsupportedKey) => Some(Msg::UnsupportedKey),
        },
        termina::Event::Paste(text) => Some(Msg::Paste(text)),
        termina::Event::WindowResized(size) => Some(Msg::Resize(size.cols, size.rows)),
        termina::Event::Mouse(mouse) => crate::pointer::from_termina(mouse).map(Msg::Mouse),
        termina::Event::Csi(Csi::Keyboard(Keyboard::ReportFlags(flags))) => {
            Some(Msg::KeyboardFlagsReport(flags))
        }
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::panic)]
mod translate_event_tests {
    use termina::escape::csi::{Csi, Cursor, Keyboard, KittyKeyboardFlags};

    use super::{Msg, translate_event};

    #[test]
    fn a_terminal_reply_nobody_asked_for_produces_no_message() {
        let event = termina::Event::Csi(Csi::Cursor(Cursor::RequestActivePositionReport));
        assert!(translate_event(event).is_none());
    }

    #[test]
    fn a_focus_change_stays_silent() {
        assert!(translate_event(termina::Event::FocusIn).is_none());
        assert!(translate_event(termina::Event::FocusOut).is_none());
    }

    #[test]
    fn a_key_rune_cannot_represent_becomes_an_unsupported_key_message() {
        use termina::event::{KeyCode, KeyEvent, Modifiers};

        let event = termina::Event::Key(KeyEvent::new(KeyCode::Insert, Modifiers::NONE));
        assert!(matches!(translate_event(event), Some(Msg::UnsupportedKey)));
    }

    #[test]
    fn an_unsupported_key_message_posts_visible_feedback() {
        use std::sync::Arc;

        use rune_core::buffer::Buffer;
        use rune_vfs::Mem;

        let mut app = crate::app::App::new(Buffer::new(""), None, Arc::new(Mem::new()), None);
        let mut effects = crate::runtime::Effects::default();
        crate::app::update(&mut app, Msg::UnsupportedKey, &mut effects);
        assert_eq!(
            crate::messages::newest_text(&app),
            Some("key not supported by rune")
        );
    }

    #[test]
    fn a_keyboard_flags_reply_becomes_a_report_message() {
        let flags = KittyKeyboardFlags::DISAMBIGUATE_ESCAPE_CODES
            | KittyKeyboardFlags::REPORT_ALTERNATE_KEYS;
        let event = termina::Event::Csi(Csi::Keyboard(Keyboard::ReportFlags(flags)));
        match translate_event(event) {
            Some(Msg::KeyboardFlagsReport(reported)) => assert_eq!(reported, flags),
            other => panic!("expected KeyboardFlagsReport, got {other:?}"),
        }
    }
}
