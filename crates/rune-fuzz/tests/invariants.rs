//! WP6.S4/S5 detection tests for the 16 invariants added on top of WP3's
//! six (`tests/tripwire.rs`, at its own 500-line-adjacent size and owned by
//! a parallel work package, is deliberately NOT touched here — this is a
//! separate, non-`#[ignore]`d file so `make test` still runs all of it),
//! plus `PANE-NO-BLEED` (the `UNDO-TOTAL` harness fix's own invariant,
//! `tests/invariants/pane.rs`), the three highlight overlay invariants
//! `HL-CLAMPED`/`HL-STALE-DROP`/`HL-NO-REFLOW` (WP7.S8,
//! `tests/invariants/highlight.rs`), and the four merge-mode invariants
//! `MERGE-DOC-ACTIVE`/`MERGE-SAVE-BLOCKED`/`MERGE-KEY-FEEDBACK`/
//! `MERGE-TITLE-CLEARED` (the merge plan's own WP7.S1,
//! `tests/invariants/merge.rs`), and `PALETTE-FOCUS-STABLE`/`PALETTE-GUARD`.
//!
//! Same pattern as `tests/tripwire.rs` (WP4.S3/S4): one hand-built BAD
//! input per invariant asserting the checker fires with the right id, one
//! well-formed companion of the same shape asserting `None`. Every checker
//! is called DIRECTLY, never through `invariant::check_all`, so first-wins
//! ordering can never mask a case.
//!
//! One test TARGET (`--test invariants`, matching the Done-when gate), but
//! split into small per-domain files under `tests/invariants/` — the file
//! budget caps any one file at 500 LoC, and one flat file for all 16
//! invariants would blow well past that.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

// `tests/invariants.rs` is itself this test binary's crate ROOT (cargo
// gives every file directly under `tests/` its own binary), so a plain
// `mod foo;` would look for a sibling `tests/foo.rs` — NOT
// `tests/invariants/foo.rs`. `#[path]` points each submodule at its real
// home under `tests/invariants/` instead.
#[path = "invariants/clipboard.rs"]
mod clipboard;
#[path = "invariants/divergent_save.rs"]
mod divergent_save;
#[path = "invariants/find.rs"]
mod find;
#[path = "invariants/highlight.rs"]
mod highlight;
#[path = "invariants/history.rs"]
mod history;
#[path = "invariants/journal.rs"]
mod journal;
#[path = "invariants/merge.rs"]
mod merge;
#[path = "invariants/merge_redivergence.rs"]
mod merge_redivergence;
#[path = "invariants/nav.rs"]
mod nav;
#[path = "invariants/palette.rs"]
mod palette;
#[path = "invariants/pane.rs"]
mod pane;
#[path = "invariants/protocol.rs"]
mod protocol;
#[path = "invariants/render_cells.rs"]
mod render_cells;
#[path = "invariants/restart.rs"]
mod restart;
#[path = "invariants/save_disk.rs"]
mod save_disk;
#[path = "invariants/save_inflight.rs"]
mod save_inflight;
#[path = "invariants/support.rs"]
mod support;
#[path = "invariants/wrap_rt.rs"]
mod wrap_rt;
