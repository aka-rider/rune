#![allow(clippy::unwrap_used, clippy::expect_used)]

use rune_tui::runtime::{Msg, forward_hangups};
use signal_hook::consts::{SIGHUP, SIGTERM};

#[test]
fn a_terminal_hangup_or_a_kill_request_becomes_a_quit_message() {
    let (tx, rx) = rune_tui::runtime::loop_channel(None);
    forward_hangups(tx).expect("install the signal watcher");

    for signal in [SIGHUP, SIGTERM] {
        signal_hook::low_level::raise(signal).expect("raise the signal at this process");
        assert!(
            matches!(rx.recv().expect("the watcher stays alive"), Msg::Quit),
            "signal {signal} must ask the run loop to quit"
        );
    }
}
