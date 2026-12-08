use std::io;
use std::sync::mpsc;

use super::pool::Pool;
use super::transmit_queue::TransmitQueue;
use super::{Cmd, Msg, PublishThreads, spawn_cmd};
use crate::term::{Guard, Screen};

pub enum Outbound {
    Raw(Vec<u8>),
    Transmit(rune_image::Transmit),
}

#[derive(Default)]
pub struct Effects {
    pub cmds: Vec<Cmd>,
    pub out: Vec<Outbound>,
    pub force_redraw: bool,
}

impl Effects {
    pub fn write(&mut self, bytes: Vec<u8>) {
        self.out.push(Outbound::Raw(bytes));
    }

    pub fn transmit(&mut self, transmit: rune_image::Transmit) {
        self.out.push(Outbound::Transmit(transmit));
    }

    pub fn raw_bytes(&self) -> Vec<Vec<u8>> {
        self.out
            .iter()
            .filter_map(|out| match out {
                Outbound::Raw(bytes) => Some(bytes.clone()),
                Outbound::Transmit(_) => None,
            })
            .collect()
    }

    pub fn transmits(&self) -> Vec<&rune_image::Transmit> {
        self.out
            .iter()
            .filter_map(|out| match out {
                Outbound::Transmit(transmit) => Some(transmit),
                Outbound::Raw(_) => None,
            })
            .collect()
    }
}

#[derive(Default)]
pub struct RedrawLatch {
    requested: bool,
}

impl RedrawLatch {
    pub fn request(&mut self) {
        self.requested = true;
    }

    pub fn take(&mut self) -> bool {
        std::mem::take(&mut self.requested)
    }
}

pub(crate) struct Sink<S: Screen = Guard> {
    pub guard: S,
    pub transmits: TransmitQueue,
    pub redraw: RedrawLatch,
    pub pool: Pool,
}

impl<S: Screen> Sink<S> {
    pub fn redraw_before_draw(&mut self) {
        if self.redraw.take() {
            self.guard.force_redraw();
        }
    }
}

pub(crate) fn discharge<S: Screen>(
    effects: &mut Effects,
    sink: &mut Sink<S>,
    tx: &mpsc::Sender<Msg>,
    publish_threads: &PublishThreads,
) -> io::Result<()> {
    for cmd in effects.cmds.drain(..) {
        spawn_cmd(cmd, tx.clone(), publish_threads, &sink.pool);
    }
    if effects.force_redraw {
        sink.redraw.request();
    }
    for out in effects.out.drain(..) {
        match out {
            Outbound::Raw(bytes) if !sink.transmits.is_pending() => {
                sink.guard.write_raw(&bytes)?;
            }
            Outbound::Raw(bytes) => sink.transmits.push_raw(bytes),
            Outbound::Transmit(transmit) => sink.transmits.push_image(transmit.into_chunks()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::{Effects, RedrawLatch, Sink, discharge};
    use crate::runtime::pool::Pool;
    use crate::runtime::{Cmd, Msg, PublishThreads, TransmitQueue};
    use crate::term::DeadScreen;

    #[test]
    fn a_request_survives_every_turn_whose_frame_was_suppressed() {
        let mut latch = RedrawLatch::default();
        latch.request();
        latch.request();
        assert!(latch.take());
    }

    #[test]
    fn a_drawn_frame_clears_the_latch_so_the_next_one_does_not_redraw() {
        let mut latch = RedrawLatch::default();
        latch.request();
        assert!(latch.take());
        assert!(!latch.take());
    }

    #[test]
    fn a_frame_nobody_asked_to_redraw_does_not_redraw() {
        assert!(!RedrawLatch::default().take());
    }

    #[test]
    fn a_failed_terminal_write_still_spawns_the_commands_of_the_same_message() {
        let (tx, _rx) = mpsc::channel();
        let mut sink = Sink {
            guard: DeadScreen,
            transmits: TransmitQueue::default(),
            redraw: RedrawLatch::default(),
            pool: Pool::new(1, tx.clone()),
        };
        let mut effects = Effects::default();
        effects.write(b"osc".to_vec());
        effects.cmds.push(Cmd::save(|| {
            Some(Msg::Posted {
                severity: crate::messages::Severity::Info,
                text: "published".to_string(),
            })
        }));
        effects.force_redraw = true;
        let publishers = PublishThreads::default();

        let discharged = discharge(&mut effects, &mut sink, &tx, &publishers);

        assert!(discharged.is_err());
        assert_eq!(publishers.running(), 1);
        assert!(sink.redraw.take());
    }
}
