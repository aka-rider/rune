use std::sync::mpsc::{self, Receiver, RecvError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, Weak};

use crate::exit_fallback::{ExitFallback, keep_or_stderr};

use super::Msg;

enum State {
    Open(Sender<Msg>),
    Closed,
}

struct Shared {
    state: Mutex<State>,
    fallback: Option<ExitFallback>,
    losses: Mutex<Vec<String>>,
}

#[derive(Clone)]
pub struct LoopTx(Arc<Shared>);

pub struct LoopRx {
    rx: Receiver<Msg>,
    shared: Weak<Shared>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Queued,
    LoopClosed,
    Lost,
}

pub fn loop_channel(fallback: Option<ExitFallback>) -> (LoopTx, LoopRx) {
    let (tx, rx) = mpsc::channel();
    let shared = Arc::new(Shared {
        state: Mutex::new(State::Open(tx)),
        fallback,
        losses: Mutex::new(Vec::new()),
    });
    (
        LoopTx(Arc::clone(&shared)),
        LoopRx {
            rx,
            shared: Arc::downgrade(&shared),
        },
    )
}

impl LoopTx {
    pub fn send(&self, msg: Msg) -> Delivery {
        match self.try_send(msg) {
            Ok(()) => Delivery::Queued,
            Err(lost) => self.keep_what_the_user_should_see(*lost),
        }
    }

    pub fn try_send(&self, msg: Msg) -> Result<(), Box<Msg>> {
        let state = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match &*state {
            State::Open(tx) => tx.send(msg).map_err(|mpsc::SendError(lost)| Box::new(lost)),
            State::Closed => Err(Box::new(msg)),
        }
    }

    pub fn losses(&self) -> Vec<String> {
        self.0
            .losses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn keep_what_the_user_should_see(&self, lost: Msg) -> Delivery {
        let Msg::Posted { text, .. } = lost else {
            return Delivery::LoopClosed;
        };
        match keep_or_stderr(self.0.fallback.as_ref(), &text) {
            Ok(()) => Delivery::LoopClosed,
            Err(e) => {
                self.0
                    .losses
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(format!("{text} (neither kept nor shown: {e})"));
                Delivery::Lost
            }
        }
    }
}

impl LoopRx {
    pub fn recv(&self) -> Result<Msg, RecvError> {
        self.rx.recv()
    }

    pub fn try_recv(&self) -> Result<Msg, TryRecvError> {
        self.rx.try_recv()
    }

    pub fn close(self) -> Vec<Msg> {
        if let Some(shared) = self.shared.upgrade() {
            *shared
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = State::Closed;
        }
        self.rx.try_iter().collect()
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::PathBuf;

    use rune_core::buffer::Buffer;
    use rune_vfs::{Mem, Vfs};

    use super::*;
    use crate::app::App;
    use crate::messages::Severity;

    const STATE_DIR: &str = "/state";

    fn posted(text: &str) -> Msg {
        Msg::Posted {
            severity: Severity::Warn,
            text: text.to_string(),
        }
    }

    fn texts(msgs: Vec<Msg>) -> Vec<String> {
        msgs.into_iter()
            .map(|msg| match msg {
                Msg::Posted { text, .. } => text,
                other => panic!("unexpected {other:?}"),
            })
            .collect()
    }

    fn channel_with_fallback(mem: &Arc<Mem>) -> (LoopTx, LoopRx) {
        let vfs: Arc<dyn Vfs + Send + Sync> = Arc::clone(mem) as _;
        loop_channel(Some(ExitFallback::new(vfs, PathBuf::from(STATE_DIR))))
    }

    fn shown_by_next_launch(mem: &Arc<Mem>) -> Vec<String> {
        let vfs: Arc<dyn Vfs + Send + Sync> = Arc::clone(mem) as _;
        let mut app = App::new(Buffer::new(""), None, Arc::clone(&vfs), None);
        app.exit_fallback = Some(ExitFallback::new(vfs, PathBuf::from(STATE_DIR)));
        crate::exit_fallback::show_pending(&mut app);
        crate::messages::problems(&app)
            .into_iter()
            .map(String::from)
            .collect()
    }

    #[test]
    fn closing_hands_back_everything_sent_before_it() {
        let (tx, rx) = loop_channel(None);
        assert_eq!(tx.send(posted("one")), Delivery::Queued);
        assert_eq!(tx.send(posted("two")), Delivery::Queued);

        assert_eq!(texts(rx.close()), ["one", "two"]);
    }

    #[test]
    fn a_posted_message_sent_after_closing_is_kept_for_the_next_launch() {
        let mem = Arc::new(Mem::new());
        let (tx, rx) = channel_with_fallback(&mem);
        assert!(rx.close().is_empty());

        assert_eq!(tx.send(posted("late warning")), Delivery::LoopClosed);

        assert_eq!(shown_by_next_launch(&mem), ["last exit: late warning"]);
    }

    #[test]
    fn a_message_that_is_not_for_the_user_is_dropped_after_closing_but_reported_as_closed() {
        let mem = Arc::new(Mem::new());
        let (tx, rx) = channel_with_fallback(&mem);
        rx.close();

        assert_eq!(tx.send(Msg::PumpGraphics), Delivery::LoopClosed);

        assert!(shown_by_next_launch(&mem).is_empty());
    }

    #[test]
    fn the_receiver_sees_the_end_once_every_sender_is_gone() {
        let (tx, rx) = loop_channel(None);
        let other = tx.clone();
        drop(tx);
        assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));

        drop(other);

        assert!(matches!(rx.try_recv(), Err(TryRecvError::Disconnected)));
    }

    #[test]
    fn a_clone_sees_the_close_too() {
        let (tx, rx) = loop_channel(None);
        let other = tx.clone();
        rx.close();

        assert!(
            matches!(other.try_send(Msg::PumpGraphics), Err(lost) if matches!(*lost, Msg::PumpGraphics))
        );
    }
}
