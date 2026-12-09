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

## CLIP-OSC52 fails on cut inside reading view (found by `make test-fuzz`)

`make test-fuzz` (the `human_session` fuzzer) deterministically reproduces a `CLIP-OSC52`
violation, unrelated to the `SCROLL-IN-DOC` invariant work that surfaced it (that work only
added a new, independent check; this failure trips an existing, older invariant). Minimal
repro script (see `crates/rune-fuzz/artifacts/proptest-regressions/human_session.txt`):

```
type hello world
diverge-disk
deliver-db-all
key char:m ctrl        (merge chord)
deliver-db-all
key char:y shift+sup    (redo? — see MergeState)
key char:m ctrl
deliver
key right shift          (extend selection)
key char:P ctrl           (toggle reading view — ReadOnly::Reading)
key char:x sup             (cmd+x, cut)
```

Panic: `CLIP-OSC52: no OSC 52 raw chunk decoded to the selected text "f"; raw chunks emitted: 0`

Cutting (cmd+x) a selection while the document is in reading view (read-only) emits no OSC 52
clipboard chunk at all — not even a copy-only fallback. Needs a real fix: either cut in a
read-only document should still copy the selection to the clipboard (just skip the delete), or
the fuzzer's own `CLIP-OSC52` invariant needs a documented read-only carve-out if that refusal
is intentional product behavior. Not investigated further — out of scope for the viewport-clamp
fix this TODO was filed alongside.

## Double adoption of a dead session's draft

Adopting a recovered scratch row at launch claims nothing in `session_documents` until the first
journal write (see `adopt_scratch_doc` in crates/rune-tui/src/db_ack.rs and `reconstruct_scratch`
in crates/rune-db/src/scratch.rs). Two launches racing before either journals can both adopt the
same row. Now that `forget_scratch` can delete a row and SQLite reuses the freed rowid
(`documents.id` has no AUTOINCREMENT), the loser can journal onto a rowid that was re-minted for
a different draft. Fix candidate: claim the row in `session_documents` at adoption time, before
binding.

## Chord labels hard-coded in user-facing text

Several messages and footer rows spell a chord by hand instead of reading it from the binding
table through `global::label_for` / `hint_for`: `^M` in `materialize_ack/reactions.rs` ("^M to
merge") and `db_ack.rs` ("[^M]erge"), and `^K` in `footer_modes.rs`. The rename hint in
`reactions.rs` rotted exactly this way when rename moved from `^R` to `F2` and was fixed in that
change, and the find panel's "finish the merge first" refusal now reads its chord from the table;
the rest will rot the same way the day their chord moves. Fix: one chokepoint that formats a
message's chord from its `GlobalCommand` (or pane command), and tests that assert the label comes
from the table.

## `^⇧P` is swallowed silently while the find panel has focus

`commands::reading::toggle` returns without a word unless the editor or the palette owns focus,
and `GlobalCommand::ToggleReadOnly` is `BarPolicy::LeaveOpen`, so pressing the reading-view chord
with the find panel focused consumes the key and changes nothing. Either the toggle should apply
to the active document regardless of which overlay holds the keyboard (the panel already works on
a read-only document), or it should say why it refused.

## Audit the other overlays' focus paths for the title-focus-exclusivity bug class

`find::take_focus` fixed a bug (OVERLAY-TITLE-EXCLUSIVE, repro `overlay-title-exclusive-03`) where a
way of focusing Find left the title field holding focus too, so two widgets took the same keystrokes.
It now refuses unless `clear_title_for_overlay` succeeds, that is, unless the title can be blurred.

Done: every title-blur caller that opens a document or a tab stops on a refused blur. The global
gate skips the commands that move focus or switch the document (`moves_focus` in `pane_command.rs`,
including search next and previous) while a refused title keeps the keyboard. A refused name posts
its warning once, and the document never switches under the name being typed.

Still open:

- Audit: nobody audited the other focus paths of each overlay (a click, a pane switch, a re-focus
  chord, a refused rename). Fix: for each overlay, list every place its focus is set, route them
  through one chokepoint like `take_focus`, and check that the fuzz invariant covers that overlay.

## The fuzzer never sees project search results

`driver/step_exec.rs` drops every `CmdKind::ProjectIndex` and `CmdKind::ProjectQuery` the update
loop spawns, and the session fixture seeds one file with no project root. So `cluster_find`'s
Workspace-filter steps (open the top hit, `⇧⏎` replace-all across files) always run against an empty
result list, and `FIND-REPLACE-NO-DISK` / `FIND-WALK-DRAINS` hold trivially. Fix candidates: seed a
small multi-file `Mem` project under a root in `Session::open` and run the index/query cmds inline
the way `ReadFile` replies are already driven, so a real walk (tab limit, queued loads, evicted
origin) is reachable from generated sessions.

## Multi-caret Enter in an ordered list rescans the run once per caret

`commands::edit_renumber::plan` calls `rune_md::continuation::renumber` for every caret that inserts
an ordered item, and each call walks the sibling run to its end. N carets in one run of M items
cost O(N x M) `parse_prefix` calls. Fix candidate: scan the run once, then give each caret the
suffix after its own line, cutting at the first `Claims` overlap.

## `syntax_to_wrap` mixes column units on rendered table lines

On a rendered (not revealed) table line the syntax-to-buffer map is the identity, so a syntax column
is a raw source byte column. `wrap_table_line` in `crates/rune-syntax/src/wrap/table.rs` gives the
extra visual rows of a Wrapped or Pivoted table line `start_col` values that sum rendered text bytes
(box-drawing characters, padding). `syntax_to_wrap` in `crates/rune-syntax/src/wrap/query.rs` then
compares the source column against those bounds, so a source column lands in an arbitrary visual row
of the line, and `wrap_to_syntax` can return a column past the source line end. This is how Down
became a no-op at the end of a wide table's last row. Vertical motion now avoids measuring a caret on
a rendered table row, but any other caller of `syntax_to_wrap` on such a line inherits the mismatch.

Candidate fix: segment 0 owns the whole source column range of the line (row 1 already claims all
source bytes through `claim_whole`). Extra rows claim a zero-width source extent. Then `syntax_to_wrap`
maps every source column to segment 0, and `wrap_to_syntax` from an extra row maps to a defined source
column.

## CUR-BOUNDS: a cursor outlives a paste that replaces the document (found by `make test-fuzz`)

`human_session` fails `CUR-BOUNDS` with `cursor id=1 position=68 anchor=0 content.len()=11
content="hello world"`: after the paste the buffer holds 11 bytes, but the primary cursor still has its
position at byte 68. Proptest regression `cc
29aeab10d520cc3e42c5f597e0e6e449b4dab888e52af4afc2479f42d29057ef`. Reproduces deterministically,
also on a checkout with the wide-table Down fix (`RUNE_FUZZ_REPLAY=<script> cargo test -p rune-fuzz
--test replay`). The script, verbatim (the seed is a mixed CJK and emoji line, a shift+Down
selection, ctrl+P, three newlines typed, then cmd+V with the clipboard set to "hello world"):

```
content \u{4f60}\u{597d}\u{4e16}\u{754c} \u{1f642} mixed CJK and emoji content \u{65e5}\u{672c}\u{8a9e}\u{306e}\u{30c6}\u{30b9}\u{30c8}\n
key down s---
key char:p --c-
type \n\n\n
type 
key char:v ---u
clip hello world
type 
```

Suspected cause: a selection whose head sits at the end of the old content survives the paste that
replaces the whole document in a new draft, so the cursor is never clamped to the new content. Not
root-caused.

## TABLE-ROW-WIDTH: a table inside a blockquote renders rows of unequal width (found by `make test-fuzz`)

`human_session` fails `TABLE-ROW-WIDTH` with `table_group 0: row 2 has summed width 15, but row 0
(same group) has width 13`. The document ends as `> |---|---|\n> |---|---|\n\n`, i.e. delimiter-only
tables inside a blockquote, typed from an empty seed. Proptest regression `cc
a34dc24fe8ca3633186aba9b660b7bc8728877acdc17b766e03dadeaa6cfd35a`. Reproduces deterministically,
also on a checkout with the wide-table Down fix (`RUNE_FUZZ_REPLAY=<script> cargo test -p rune-fuzz
--test replay`). The script, verbatim:

```
content 
type > 
type |---|---|
key up -a-u
type \n\n\n
key char:c ---u
key pageup ----
key down sa--
key right ----
key char:  ----
```

Not root-caused.

## SAVE-CLEAN-MATCHES-DISK fired once (found by `make test-fuzz`)

One 1500-case `make test-fuzz` run reported `SAVE-CLEAN-MATCHES-DISK` with `disk=None
content="h {feff}hello"`: the buffer held a U+FEFF byte-order mark mid-text and the invariant found
no disk content to compare it against. The run's artifact was not kept and the failure has not
reproduced since (the default 512-case run passes), so there is no script. Next step: rerun with a
large `RC=` and a few `RS=` seeds until it recurs, then keep the artifact and root-cause it.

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

## Persistent undo: neither the redo tail nor a long session's history is capped on disk

`rune-db`'s `history::replay` only hides everything older than the newest 1000 `done` steps (never
past the undo position) from the lineage it returns; it deletes nothing. Rows are deleted only by
`history::trim_to_cap`, and its sole caller is `succession::adopt_dead_lineage`, so the cap is
enforced once per restart. Two consequences:

- A session parked deep in undo (more than 1000 undone steps) keeps its whole redo tail.
- A single long session's `events` table grows without bound. Every reopen of a document in it reads
  and verifies every row after the snapshot nearest the cap floor, so the cost of a reopen and the
  size of the store grow with the length of the session.

Fix: trim in the same load-time transaction that computes the lineage, which is only safe while no
binding has numbered undo positions against the rows (see `trim_to_cap`), or make the writer trim
as it appends. Delete the far end of the redo tail the same way.

## Persistent undo: untitled drafts do not carry their history across a restart

`succession::adopt_dead_lineage` hands a dead session's events, snapshots and observations to the next
session that opens the same disk-backed document. An untitled draft is reconstructed by `scratch.rs`
instead, which rebuilds its content but not its undo steps, so a draft recovered after a restart starts
with an empty undo stack. Fix: make scratch reconstruction re-own the dead session's rows the same way.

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

## The Tabs pane shows the preview row only when it has a spare row

The italic preview row is appended after the tab rows in `opentabs/render.rs`, so a tabs section
filled to its height by tab rows (or hidden while the results list takes over the left column for
2+ matching files) does not list it; the title bar and the editor still show the previewed file.
Reserving a row for the preview would mean the tab window (`painted_tabs`, `entry_rows`) and the
scroll/ensure-visible maths all subtract it.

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

Failed twice in about ten full `cargo test -p rune-tui` runs while other cargo builds loaded the machine, and passed
in isolation: the final `rig.history() == ["beta"]` assertion saw a different history. `settle_history` runs the
`SearchHistory` cmds inline, so the race is between those and the store thread's own writes. Find the unordered
step and make the test wait on the event it needs, not on timing.

## Forge CI never builds the flake

Nothing on the forge installs Nix. `.forgejo/workflows/` and `scripts/ci/setup.sh` build only with cargo, so
no forge job runs `make nix-build`. The only flake build is `.github/workflows/nix.yml`, and it runs after a
release is published. A drift between `rust-toolchain.toml` and what nix builds ships unnoticed until then: the
flake once used the nixpkgs rustc instead of the pinned toolchain, and that drift shipped in 1.5.3. Fix: install
Nix on the forge runner in `scripts/ci/setup.sh`, then add `make nix-build` to `ci-nightly` in the Makefile.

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

## rune-vfs `mem/mod.rs` is over the 500-line limit

`crates/rune-vfs/src/mem/mod.rs` is 530 lines: the in-memory `Mem` filesystem (lines 1-400) and its `#[cfg(test)] mod tests` (lines 401-530). Split candidate: move the test module into `crates/rune-vfs/src/mem/tests.rs` and register it as `#[cfg(test)] mod tests;`, which leaves `mod.rs` near 400 lines.

## An exit report that stderr cannot take is lost

After a hangup the terminal is gone, so the exit report (`runtime::stderr_report`) cannot be written and
it is dropped. The writer no longer panics on that (the old `eprintln!` aborted during unwind), but a
lost report can hide that the next launch may restore older text. Fix: when the stderr write fails, store
the report lines under one `ui_settings` key through the recovery store before it shuts down, and have
the next launch post them as errors and delete the key. If the store itself is the failure, nothing can
be persisted and the loss stays accepted.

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

## A link-open failure that lands during quit is dropped

`CmdKind::OpenExternal` runs on the pool and settle does not wait for it, so a failed `open` of a link clicked
just before quit posts its warning after the loop has stopped reading. It changes no user data, which is why
it is not waited on today. Fix: route it through `must_finish_before_exit` and add it to `Waiting`.

## rune-db `succession_tests.rs` is over the 500-line limit

`crates/rune-db/src/succession_tests.rs` is 515 lines: the `World` fixture (lines 1-140) and 17 tests of adopting a dead session's lineage. Split candidate: move the outside-change tests (`an_outside_change_*`, `a_reload_of_an_unchanged_file_*`, `a_buffer_undone_to_the_baseline_*`, `a_disk_text_shown_before_*`) into `crates/rune-db/src/succession_outside_tests.rs`, with `World` moved to a shared `succession_world.rs` fixture module that both files import.
