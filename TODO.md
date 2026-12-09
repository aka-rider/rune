# TODO

## Linux package repositories

Native Linux packages (`.deb`, `.rpm`, `.pkg.tar.zst`) now build and publish via nfpm
on each release. Currently packages are point downloads from GitHub Releases only —
no automatic updates. Follow-up work for usable Linux distribution support:

- **AUR** — `rune-bin` package for Arch users
- **Fedora COPR** — enable `dnf upgrade rune`
- **Hosted apt repo** — e.g. Cloudsmith, for `apt upgrade rune`
- **cargo-dist shell installer** — `curl ... | sh` one-liner

Prerelease versions skip package publishing (gated in workflow); future repos should
inherit that behavior.

## Chord labels hard-coded in user-facing text

Several messages and footer rows spell a chord by hand instead of reading it from the binding
table through `global::label_for` / `hint_for`: `^M` in `materialize_ack/reactions.rs` ("^M to
merge") and `db_ack.rs` ("[^M]erge"), and `^K` in `footer_modes.rs`. The rename hint in
`reactions.rs` rotted exactly this way when rename moved from `^R` to `F2` and was fixed in that
change, and the find panel's "finish the merge first" refusal now reads its chord from the table;
the rest will rot the same way the day their chord moves. Fix: one chokepoint that formats a
message's chord from its `GlobalCommand` (or pane command), and tests that assert the label comes
from the table.

## Audit the other overlays' focus paths for the title-focus-exclusivity bug class

`find::take_focus` fixed a bug (OVERLAY-TITLE-EXCLUSIVE, repro `overlay-title-exclusive-03`) where a
way of focusing Find left the title field holding focus too, so two widgets took the same keystrokes.
It now refuses unless `clear_title_for_overlay` succeeds, that is, unless the title can be blurred.

Done: every title-blur caller that opens a document or a tab stops on a refused blur. The global
gate skips the commands that move focus or switch the document (`moves_focus` in `pane_command.rs`,
including search next and previous) while a refused title keeps the keyboard. A refused name posts
its warning once, and the document never switches under the name being typed.

Also done: the focused pane is written in one place (`App::land` in `focus/mod.rs`, behind the
private `PaneFocus` field), so `focus_title` and `refocus_title` now clear the explorer type-ahead
search and refresh the messages pane flag like every other focus move. `FocusChange` is
`#[must_use]`; callers that have nothing left to decide call `focus_pane`.

Still open: the find panel's own `focused` flag. `take_focus` sets it, `accept_location` clears it,
and `navigating_as_panel` writes back whatever value it saved before a navigation, which can focus
the panel without the title-blur check. Fix: make that flag writable only through those three
functions (a private-field type like `PaneFocus`), then extend the OVERLAY-TITLE-EXCLUSIVE fuzz
invariant to cover a navigation that lands while the panel is focused.

## The fuzzer still drops four effect kinds and never fires the search debounce

The session driver now parks `ReadDir`, `ReadFile`, `ProjectIndex` and `ProjectQuery` cmds and answers
them on `Action::Deliver`. Four kinds are still dropped without a reply: `ImageDecode`, `ImageEncode`,
`SearchHistory` and `BootstrapView`. Each needs its own reply path (the history ones read through the
store's reader thread, so a replay must wait for that thread first). Also, the app's timers have no
channel in the fuzz session, so `ProjectSearchDebounce` never fires: a query typed after the index has
finished never reaches `ProjectQuery`. Fix candidate: an `Action` that delivers a `Msg::Timer` for it,
like `ConfirmTimeout`. The invariants `FIND-REPLACE-NO-DISK` and `FIND-WALK-DRAINS` only look at the
seed document's file, not at the seeded sibling files.

## The caret is not drawn on a rendered image's rows

When the caret sits on the anchor line of a rendered image (`![alt](path)` with the image shown), the
editor draws no caret cell on the image's rows. Vertical motion still moves through the line, because
`CaretRows` in `crates/rune-md/src/snapshot/caret_rows.rs` places the caret on the anchor's wrap row,
but the user cannot see where the caret is until it leaves the image. Fix candidate: draw the caret on
the anchor row's first cell, or reveal the image's source line while the caret is on it, the way a
table reveals.

## Add cursor above/below does nothing, silently, at the document's edges

`add_cursor` in `crates/rune-tui/src/commands/multi.rs` returns without feedback when the extreme
cursor is already on the first line (above) or the last line (below). The keystroke is swallowed.
Fix: post the same "Start of document" / "End of document" message vertical motion posts
(`editor_exec::document_edge_message`).

## Flaky test: `runtime::exit_settle::tests::input_while_quitting_is_answered_with_what_is_pending`

Failed once in a full `cargo test -p rune-tui -p rune-md -p rune-syntax` run while other cargo builds
loaded the machine, and passed five times in isolation. The second frame showed "quitting — closing
the recovery store…" instead of the repeated "waiting for 1 recovery write" status: the store write
finished before the key was answered. Make the test hold the recovery write until the key's frame is
captured, instead of racing the store thread.

## Flaky test: `runtime::highlight_cmd::tests::a_single_expensive_region_still_parses_among_many_cheap_ones`

Failed once in a full `cargo test -p rune-tui` run while other cargo builds loaded the machine: the
expensive region did not get its parse result ("must get a real budget, not the crowd's share"). The
pass and parse budgets are wall-clock, so a loaded machine runs them out. Make the budget clock
injectable and drive it from the test, so the test does not depend on how fast the machine parses.

## SAVE-CLEAN-MATCHES-DISK fired once (found by `make test-fuzz`)

One 1500-case `make test-fuzz` run reported `SAVE-CLEAN-MATCHES-DISK` with `disk=None
content="h {feff}hello"`: the buffer held a U+FEFF byte-order mark mid-text and the invariant found
no disk content to compare it against. `disk=None` means the seed path no longer existed on the
fake disk (for example after a trash or rename) while the document stayed clean after a save. The run's artifact was not
kept and the failure has not reproduced since: 1,300 more cases (one unpinned 400-case run, and `RS=11`,
`RS=22`, `RS=33` at 300 cases each, all after the fuzzer began answering project search effects) all
passed. There is no script. Next step: rerun with a large `RC=` and more `RS=` seeds until it recurs,
then keep the artifact and root-cause it. Check first whether the invariant should skip a seed path
that a trash or rename removed.

## Word wrap off: a very long line costs O(line) per frame

With wrap off, `build_rows` in `render/mod.rs` builds a `Cell` for every grapheme of every visible logical line
and `hscroll::scroll_columns` then drops the leading ones. A single 1 MB line (200k words) costs about 86 ms per
frame in a release build, with the caret at the end of it. Every pass between the two (`code_bg::fill_row`,
`overlay::place_caret`, `paint_range`, the decor prefix) indexes a row by cumulative cell width from column 0, so
the leading drop cannot move before cell building without making all of them window-relative. A trailing clip
alone would not help the worst case: the caret at the end of the line keeps `scroll_col` near the line length.
The edit path is O(line) as well: one key press on that line takes about 38 ms (`caret_cell` and `visual_col` walk
the whole line in `document/sync.rs`, plus the per-edit syntax and wrap passes). Split candidate: pass a
`Range<usize>` window of visual columns into `segment_cells` and carry a per-row column origin that the overlay
passes subtract, and give `visual_col` a line-start index. Not guarded by `make perf-guard` until it is fixed.

## Word wrap off: no horizontal wheel scroll

With wrap off the view scrolls sideways only to follow the primary caret. A horizontal wheel or
shift+wheel notch does nothing to `scroll_col`, so a user with the mouse cannot look at the far end of a
long line without moving the caret there. Candidate fix: a scroll command that sets `scroll_col` directly
and arms a column analogue of `ScrollMode::Independent`, so `reconcile_col` snaps the caret instead of the view.

## Word wrap off: dragging a selection does not scroll past the right edge

A mouse drag that selects text on an unwrapped line cannot reach text beyond the pane's right edge: the view
does not auto-scroll sideways while the pointer is held outside the pane. Needs a drag tick (a timer
message, never a sleep) that advances `scroll_col` while the pointer is held outside the pane.

## Word wrap is not remembered across restarts

`Viewport::wrap_mode` lives on the in-memory `Document` and is never written to the recovery store, so every
launch and every reopened tab starts wrapped. The choice is per document and per session only. Persisting it
needs a column in a new `rune-vN.db` file or a nullable column on an existing table, per the schema rules in
the constitution.

## Word wrap off: horizontal scroll follows only the primary caret

`Document::scroll_to_cursor` feeds only the primary cursor's column to `Viewport::reconcile_col`. A secondary
cursor beyond the right edge of an unwrapped line is painted nowhere and nothing scrolls to reveal it, so a
multi-cursor edit can change text the user cannot see. Candidate fix: reveal the cursor the last command
moved or added, not only the primary one.

## Persistent undo: the redo tail and a long session's history are never trimmed while it runs

`history::replay` keeps a window of the lineage: the 1000 newest done steps counted back from the undo
pointer, plus the whole redo tail after it. Steps older than the window are hidden from the lineage but not deleted. Rows go only through
`history::trim_to_cap`, whose sole caller `succession::take_over_lineage` (a dead session's file or draft)
runs once per restart, and only then does the user see `HistoryLoss::Truncated`. Two consequences:

- A session parked more than 1000 steps deep in undo keeps every redo step; the window caps only the done side.
- A single long session's `events` table grows without bound. Every reopen reads and verifies every row after
  the snapshot nearest the window floor, so the cost of a reopen and the size of the store grow with the
  length of the session.

Fix: trim in the same load-time transaction that computes the lineage, which is only safe while no binding
has numbered undo positions against the rows (see `trim_to_cap`), or make the writer trim as it appends.
Cap the far end of the redo tail the same way.

## Persistent undo: a dead session without a saved baseline is not adopted

`adopt_dead_lineage` declines a dead session that has no `saved_obs` for the document, because the
adopted lineage would then have no baseline for `sync` to compare against. Every load records one, so
this only happens for a damaged store; the draft is still inherited through `find_inheritable_draft`,
as one bridge step instead of step by step.

## Persistent undo: two tabs on hard links of one file share one undo position

Two hard links of a file resolve to one inode, hence one recovery-store document row, and the writer
keeps a single `current_seq` per (session, row). The second tab is no longer seeded with the first
tab's stored lineage (it says so), but both tabs still move the same `current_seq` when they undo or
redo. Fix: key the writer's undo position by binding token instead of by row.

## The Tabs pane can still hide the preview row in two layouts

The preview row now takes a row from the tab window, so a full tab list still lists it. Two cases stay
unlisted: a one-row Tabs pane keeps its only row for the tab, and while the results list takes over the
left column for 2+ matching files the Tabs pane is not drawn at all. In both the title bar and the editor
still name the previewed file. Decide whether either needs its own cue.

## Forge CI: runners, labels, and limits are unverified

`.forgejo/workflows/` was written against the Forgejo docs, not a live runner. To check on the first pushes
and fix in the workflows (then bump "Nightly checked" in `CLAUDE.md`):

- Runner label `ubuntu-latest` (an x86_64 Docker runner with a C compiler, `make`, `curl`) must be registered
  on the forge.
- The runner's `runner.timeout` and the server's `[actions] ENDLESS_TASK_TIMEOUT` both default to 3h. The
  nightly job needs 200 minutes (150 of fuzzing), so both must be raised to at least 4h.
- No dependency cache: `scripts/ci/setup.sh` and the cargo build start cold on Docker runners. Persistent
  host runners keep `target/` between runs. Add a cache only after Forgejo's cache server is confirmed on.
- The `rune-vfs` exchange tests need a filesystem with `RENAME_EXCHANGE`; an overlayfs container may fail them.
- `make perf-guard` is not in `ci-basic` or `ci-nightly`: its wall-clock budgets will flake on shared runners.
- `make mutants` has no CI job (`.cargo/mutants.toml` mentions a PR-scoped `--in-diff` job).
- `.github/workflows/test.yml` is manual-only now; delete it when the forge has been the gate for a while.
- The forge's `DEFAULT_ACTIONS_URL` must resolve `actions/checkout`.
- The nightly now builds the flake: `scripts/ci/nix-setup.sh` (run by `make ci-setup-nix`) installs Nix with
  the Determinate installer in no-daemon mode, and `ci-nightly` runs `make nix-build`. Only `bash -n` and
  `shellcheck` have run. A live runner must confirm that the runner is root (or the installer can sudo), that
  `curl` and `git` exist, that `nix` stays on `PATH` between steps through `GITHUB_PATH`, that the Nix sandbox
  works inside the Docker runner (if not, set `sandbox = false` in the script), and that a cold
  `make nix-build` fits the 200-minute budget. A failure here means the flake no longer matches
  `rust-toolchain.toml`: the drift that shipped in 1.5.3.
- No fuzz round has been timed on a runner. Measure one `make test-fuzz` (RC=512) and tune the 20-minute kill in
  the `ci` profile of `.config/nextest.toml` and `FUZZ_MINUTES` to fit.

## macOS is not tested anywhere in CI

The forge has no macOS runner, so it runs Linux build, lint, test and fuzz only. The only macOS build in CI
is GitHub's release job (`dist` on `macos-15`, `aarch64-apple-darwin`). macOS tests and fuzzing run locally
on a Mac, so a macOS-only regression can reach a release unseen. Follow-up, pick one:

- Register a macOS runner on the forge and put `macos-arm64` back in the `ci.yml` and `nightly.yml` jobs.
- Add a GitHub macOS test job (`make ci-basic`) that runs at release time, before `dist` publishes.

A Linux cross build is not a substitute, and it needs an Apple SDK. `trash` links Foundation (through
`objc2-foundation`), `libobjc` and `libiconv`, and zig bundles none of their `.tbd` stubs: the link fails
with `unable to find dynamic system library 'objc'`. `cargo zigbuild --release --target aarch64-apple-darwin
-p rune-cli` with `SDKROOT` pointing at an unpacked `MacOSX14.5.sdk` links fine on zig 0.15.2 and fails on
zig 0.14.1 (it prefixes the sysroot onto absolute `-L` paths). All the C code (32 tree-sitter grammars,
bundled SQLite, zstd, onig) compiles with `zig cc` without an SDK. The Apple SDK license limits it to
Apple-branded hardware, which is why `make cross-compile-from-linux-to-macos` stays a manual local target.

## Forge CI: monitoring from the console

No branch can reach forge CI yet, so `make test` and the fuzzer have not run on the forge for any change.

- The repository has no `forge` remote: `git remote -v` lists only `origin` (GitHub), and no forge URL appears
  in git config, the Makefile, `.forgejo/` or the environment.
- The console utility is `fj` (forgejo-cli) at `/run/current-system/sw/bin/fj`, but it has no login:
  `fj auth list` prints "No logins", and `fj whoami` fails with `unexpected status code 410 Gone`.
- `fj actions` offers `tasks`, `variables`, `secrets` and `dispatch`, with no run list and no log-follow mode.

Fix: add the `forge` remote, log `fj` in, find how to list runs and follow a run's log with this Forgejo
version, and record the exact commands in `CLAUDE.md`.

## Forge CI: endgame, feature to forge to trunk on GitHub to release

Today a human merges to `main` on the forge and `cut-release.yml` runs on GitHub. Still to build:

- **Trunk to GitHub**: a Forgejo push mirror (repo Settings, Mirror settings, GitHub PAT with `public_repo`
  and `workflow`) or a workflow on the forge that pushes `main` to `origin` after `ci-basic` passes on
  `main`. A mirror force-pushes and would also push the `nightly-ok` tag to GitHub.
- **Auto-merge**: merge a feature branch into `main` on the forge when its checks succeed (the API's
  `merge_when_checks_succeed`), with branch protection requiring the `CI / basic` checks.
- **Auto-cut release**: after a passing nightly on `main`, run `cargo release` on the forge and dispatch
  `release.yml` on GitHub with a token (`gh workflow run release.yml --field tag=v<version>`). The release
  workflows are cargo-dist generated for GitHub and stay there; only the trigger moves.
- `nightly.sh mark` pushes a tag with the workflow token, which needs write access to the repository.
  If Forgejo's default token cannot push tags, give the workflow a repository secret with a deploy key.

## Flaky test: `find::scope_tests::closing_the_origin_document_under_an_open_panel_repoints_the_panel_and_its_history`

The test rig dropped the `Effects` that store acknowledgements produced and bypassed the runtime's post-update
step; it now feeds acks through `update` and runs every history load it collects after the last ack. That removes
the lost-load hazard but is not proven to be the cause: the original failure (twice in about ten full runs under
build load) did not reproduce on Linux in 500 runs of the test under 16 busy loops, and each ack in the test
produces no cmd today. If it fails again, keep the assertion output: an empty history means a failed or stale
load, any other list means the wrong document's rows.

## Cargo manifest warns: `package.homepage` is redundant with `package.repository`

`cargo` prints `cargo::redundant_homepage` on every build and lint run, from `crates/rune-cli/Cargo.toml`
(`homepage` and `repository` are both `https://github.com/aka-rider/rune`). It is a warning, not an error, so
`make lint` passes. Fix: drop `homepage` from that manifest, or keep it and drop `repository`, after checking
that the release tooling (`cargo-dist`, the Homebrew formula) does not read the one that goes.

## Up or Down after typing jumps to column 0

Every edit batch that `commit_edits_with_followers` (`crates/rune-tui/src/commands/edit_core.rs`) applies places
each landed caret with `desired_col: VisualCol(0)`, and no later step recomputes it. Vertical motion reads
`desired_col` to pick the target column, so typing `X` at the end of a 12-column line and pressing Up lands the
caret at column 0 of the line above, not at its end. Found while writing `typing_after_a_vertical_move_is_one_group`
in `crates/rune-tui/tests/undo_groups.rs`. Fix: set `desired_col` from the landed caret's visual column (the same
wrap-aware conversion `nav.rs` uses) when the batch places the caret.

## A failed undo-history replay turns into "no history" without a reason

`crates/rune-db/src/history.rs` calls `reapply_verified(...).ok()?` at two places, near lines 241 and 255. A
replay that fails therefore returns `None`, the same value as a document that has no undo history. The
error says why the replay failed: a mismatched deleted text, or an edit out of bounds. It is dropped, so
nothing reports it to the user or to a log, and nothing can tell a corrupt history apart from an empty one.
Since the in-place apply change, edits that overlap after earlier edits shifted them are refused, so a
corrupt row now takes this path too.

Fix: return the error to the caller, which reports it with the history-loss warning it already posts for the
user (`HistoryLoss`), at its severity.

## `make test` and `make test-fuzz` do not run in the devbox

Both targets call `cargo nextest`, and the devbox environment does not install `cargo-nextest`. A local run must
therefore call `cargo test` directly, for example:

```
PROPTEST_CASES=512 cargo test -p rune-fuzz --test human_session -- --ignored --exact human_session
```

That path skips the nextest profiles in `.config/nextest.toml`, including the `ci` profile's timeout. Fix: add
`cargo-nextest` to `devbox.json`, or have the Makefile fail with a clear message when it is missing.


## A draft named while the recovery store is dead leaves its scratch row behind

Confirmed through the rune-cli bootstrap harness. When the store writer is dead, three plain paths publish
the file without being able to forget the draft's scratch row, because the store that holds the row is the thing
that is down: naming a draft (`commit_plain` then `create_plain` in `rename_create.rs`), a later F2 rename of a
named draft (`commit_plain` with a `from` path), and a save (`save_directly`, reached when the store is gone
before or during the save). After the next launch with a healthy store, the same text comes back as an
`Untitled` draft next to the file. No words are lost, but the duplicate is wrong. Today the user gets a
warning when any of these publishes succeeds and the document still holds a draft row
(`warn_if_draft_row_outlives_publish`) saying the draft may reappear.

No clean fix exists inside the store. `intended_path` is set only for a draft created by a launch argument, so
a draft named with F2 has no path to compare against at the next launch. A real fix needs a record that
survives a dead store (a ledger file next to the database, holding row id, named path, and content hash). At
the next open, rune-db would drop a row only after reading the named file back and finding the same bytes.
A row that went stale after the store died must stay, because its text is not in the file. That is a second
persistence channel for a duplicate that harms no data, so it is not done.

A draft whose row was still being created when the store failed is detached without its row id. It gets no
warning, though its row may still reappear.

## Fuzz: no generated session reopens the recovery store degraded

`RESTART-DRAFTS` and `RESTART-UNDO` now excuse a lost draft or a shorter undo history only when the
app showed its recovery-degraded banner (`Disclosed.recovery_degraded`, read from `App::db_banner`
before or after the relaunch). Only `Session::block_store_reopen` reaches that path, and only tests
call it; no `Action` does, so `make test-fuzz` never reopens degraded. Two things stand in the way
of an `Action`. First, after a degraded relaunch the old store file still holds the drafts, so a later
healthy `Restart` brings them back and `RESTART-DRAFTS` reports them as resurrected: the driver must
remember which drafts that file still owns. Second, `open_file_store` still refuses a session whose
first open is degraded (a full disk): it now names the warning in the error, but the session does not
start.

## A link-open failure that lands during quit is dropped

`CmdKind::OpenExternal` runs on the pool and settle does not wait for it, so a failed `open` of a link clicked
just before quit posts its warning after the loop has stopped reading. It changes no user data, which is why
it is not waited on today. Fix: route it through `must_finish_before_exit` and add it to `Waiting`.

## `a_save_thread_that_finishes_after_the_wait_began_still_lands_its_reply` flaked once

In `crates/rune-tui/src/runtime/exit_settle_tests.rs`, the test failed its final assertions once in a full
`cargo test -p rune-tui` run while other builds loaded the machine, and passed alone, so it depends on
thread timing. The gate opens on the first frame callback, and the save thread races the settle loop's
wait. Find which of the last four assertions failed (run it in a loop under `taskset` or a busy loop) and make the order
of events explicit (a channel handshake, no timing).

Unconfirmed hypothesis: `settle_exit` breaks as soon as `Waiting` is empty, which can happen after the thread's
`SaveDone` reply but before its `PublishThreadExited` message, so the final `assert_eq!(saves.running(), 0)` sees 1.
Fix candidate: break only when `Waiting` is empty and `PublishThreads::running()` is 0, so settle drains every publish
thread; the announcement text must then cope with an empty `describe`.

## The exit report loses what fails after the store closes

`exit_report::persist` keeps the settle-time report lines in the recovery store (`ui_settings` key `exit_report`),
and the next launch posts them as errors and clears the key by overwriting it with an empty value (the store has
no delete). Two gaps remain. Errors that `shutdown_store` itself returns come after the write, so they only reach
stderr, and `stderr_report` still ignores a failed write (`let _ = writeln!`), which after a hangup drops them.
Fix: send `shutdown_store` failures to a sink that survives the terminal, for example a fallback file under the
state directory, and make `stderr_report` return its write error to the caller.
