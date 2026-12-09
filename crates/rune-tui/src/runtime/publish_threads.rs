use std::cell::Cell;
use std::sync::mpsc;
use std::thread;

use super::pool::run_and_reply;
use super::{Cmd, CmdKind, Msg};

#[derive(Default)]
pub struct PublishThreads {
    running: Cell<usize>,
    external_opens: Cell<usize>,
}

impl PublishThreads {
    pub(crate) fn spawn(&self, cmd: Cmd, tx: mpsc::Sender<Msg>) {
        let kind = cmd.kind();
        self.running.set(self.running.get() + 1);
        if kind == CmdKind::OpenExternal {
            self.external_opens.set(self.external_opens.get() + 1);
        }
        thread::spawn(move || {
            run_and_reply(cmd, &tx);
            let _ = tx.send(Msg::PublishThreadExited { kind });
        });
    }

    pub(crate) fn observe(&self, msg: &Msg) {
        if let Msg::PublishThreadExited { kind } = msg {
            self.running.set(self.running.get().saturating_sub(1));
            if *kind == CmdKind::OpenExternal {
                self.external_opens
                    .set(self.external_opens.get().saturating_sub(1));
            }
        }
    }

    pub fn running(&self) -> usize {
        self.running.get()
    }

    pub fn external_opens(&self) -> usize {
        self.external_opens.get()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[test]
    fn a_thread_counts_as_running_until_its_exit_message_is_seen() {
        let (tx, rx) = mpsc::channel();
        let threads = PublishThreads::default();
        threads.spawn(
            Cmd::save(|| {
                Some(Msg::Posted {
                    severity: crate::messages::Severity::Info,
                    text: "reply".to_string(),
                })
            }),
            tx,
        );

        assert!(matches!(rx.recv(), Ok(Msg::Posted { .. })));
        let exited = rx.recv().expect("the thread announces its exit");
        assert!(matches!(exited, Msg::PublishThreadExited { .. }));

        assert_eq!(
            threads.running(),
            1,
            "a thread still counted must have its reply and exit message unread"
        );
        threads.observe(&exited);
        assert_eq!(threads.running(), 0);
    }
}
