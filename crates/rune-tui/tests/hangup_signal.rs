#![allow(clippy::unwrap_used, clippy::expect_used)]

use rune_tui::runtime::{Msg, QuitSignal, forward_hangups};
use signal_hook::consts::{SIGHUP, SIGTERM};

#[test]
fn a_terminal_hangup_or_a_kill_request_becomes_a_signal_message() {
    let (tx, rx) = rune_tui::runtime::loop_channel(None);
    forward_hangups(tx).expect("install the signal watcher");

    for (signal, expected) in [
        (SIGHUP, QuitSignal::Hangup),
        (SIGTERM, QuitSignal::Terminate),
    ] {
        signal_hook::low_level::raise(signal).expect("raise the signal at this process");
        assert!(
            matches!(rx.recv().expect("the watcher stays alive"), Msg::Signal(kind) if kind == expected),
            "signal {signal} must ask the run loop to quit as {expected:?}"
        );
    }
}
