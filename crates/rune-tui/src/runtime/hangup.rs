use std::io;
use std::thread;

use signal_hook::consts::{SIGHUP, SIGTERM};
use signal_hook::iterator::Signals;

use super::{Delivery, LoopTx, Msg};

pub fn forward_hangups(tx: LoopTx) -> io::Result<()> {
    let mut signals = Signals::new([SIGHUP, SIGTERM])?;
    thread::spawn(move || {
        for _ in signals.forever() {
            if tx.send(Msg::Quit) == Delivery::LoopClosed {
                return;
            }
        }
    });
    Ok(())
}
