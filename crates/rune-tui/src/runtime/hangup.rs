use std::io;
use std::thread;

use signal_hook::consts::{SIGHUP, SIGTERM};
use signal_hook::iterator::Signals;

use super::{Delivery, LoopTx, Msg, QuitSignal};

pub fn forward_hangups(tx: LoopTx) -> io::Result<()> {
    let mut signals = Signals::new([SIGHUP, SIGTERM])?;
    thread::spawn(move || {
        for signal in signals.forever() {
            let kind = if signal == SIGTERM {
                QuitSignal::Terminate
            } else {
                QuitSignal::Hangup
            };
            if tx.send(Msg::Signal(kind)) != Delivery::Queued {
                return;
            }
        }
    });
    Ok(())
}
