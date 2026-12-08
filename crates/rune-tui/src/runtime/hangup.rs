use std::io;
use std::sync::mpsc;
use std::thread;

use signal_hook::consts::{SIGHUP, SIGTERM};
use signal_hook::iterator::Signals;

use super::Msg;

pub fn forward_hangups(tx: mpsc::Sender<Msg>) -> io::Result<()> {
    let mut signals = Signals::new([SIGHUP, SIGTERM])?;
    thread::spawn(move || {
        for _ in signals.forever() {
            if tx.send(Msg::Quit).is_err() {
                return;
            }
        }
    });
    Ok(())
}
