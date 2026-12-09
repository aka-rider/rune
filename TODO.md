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
`#[must_use]`; callers that have nothing left to decide call `set_focus_pane(..).ignore_refused()`.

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

## A one-column table is laid out one cell wider than a pane of 15 cells

`choose` and `emit_table` in `rune-md` use the frame overhead `4n - 1` for the Wrapped layout, but a boxed
row is `3n + 1` cells of frame; the two agree only at 2 columns (`choose`'s docs call this accepted). At
n = 1 the Wrapped content budget is one cell too wide: a one-column table with a long cell renders a 16-cell
box in a 15-cell pane, quoted or not. For n >= 3 the budget is too narrow, so wide tables wrap earlier than
they need to. Fix: one `frame_overhead(n)` of `3n + 1` shared by `choose` and `emit_table`, then re-pin the
threshold tests in `table/layout_tests.rs`.

## A table in a blockquote shows no quote bar

`wrap_table_line` in `rune-syntax/src/wrap/table.rs` gives every table segment `decor: None`, so a table inside
`> ` has display rows with no quote bar (`table_in_quote_width.rs` measures a decor of 0 cells on them), though
the blockquote arm of the emitter pushes the bar onto each of its lines. `table_in_quote_width.rs` pins that
a quoted table fits the pane today; when the bar is drawn, the layout width must shrink by the decor's cells
in the same change (one "content width available to a line" in `emit_table`).

## Persistent undo: shared-row support outlives the last route that shares a row

An external rename that leaves an unsettled tab at the old path now moves that tab to a draft row of
its own (`reunite::give_own_row`) once the fresh tab at the new path has bound the file's row. The
new tab cannot be the one that moves: `documents` keeps `path` and `(inode, device)` unique, and the
row has already moved to the new path. Two gaps remain:

- When the old-path tab has a save in flight or an active merge, it is not moved, so both tabs still
  bind one row and share one undo position. Moving it then needs the save or merge to finish first.
- No chokepoint refuses a second binding of a bound row, so the shared-row machinery is still live
  code: `resolve_drift`'s `documents_bound_to(db_id).len() > 1` branch, the joining half of
  `install_or_join_file_binding`, the probe fan-out in `finish_ack`, and the tests that fabricate a
  shared row through `set_doc_db_for_test` (`g7_shared_file_baseline.rs`, `db_wiring_cas_baseline.rs`).
  Once the first gap is closed, bind through one function that refuses a bound row, and delete the
  rest.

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

## Cargo manifest warns: `package.homepage` is redundant with `package.repository`

`cargo` prints `cargo::redundant_homepage` on every build and lint run, from `crates/rune-cli/Cargo.toml`
(`homepage` and `repository` are both `https://github.com/aka-rider/rune`). It is a warning, not an error, so
`make lint` passes. Fix: drop `homepage` from that manifest, or keep it and drop `repository`, after checking
that the release tooling (`cargo-dist`, the Homebrew formula) does not read the one that goes.

## `make test` and `make test-fuzz` do not run in the devbox

Both targets call `cargo nextest`, and the devbox environment does not install `cargo-nextest`. A local run must
therefore call `cargo test` directly, for example:

```
PROPTEST_CASES=512 cargo test -p rune-fuzz --test human_session -- --ignored --exact human_session
```

That path skips the nextest profiles in `.config/nextest.toml`, including the `ci` profile's timeout. Fix: add
`cargo-nextest` to `devbox.json`, or have the Makefile fail with a clear message when it is missing.

## A link opener that fails after quit is not reported

`CmdKind::OpenExternal` runs on its own detached thread with null stdio, and quit never waits for it, because
`xdg-open` can stay alive as long as the browser does. A spawn failure is posted at once. A non-zero exit
status that arrives after the loop stopped reading is dropped. Fix candidate: spawn only, and have a
reaper report its exit status to the next launch through the exit report.

## The exit report loses what fails after the store closes

`exit_report::persist` keeps the settle-time report lines in the recovery store (one `exit_reports` row per
exit), and the next launch posts them as errors and deletes only the rows it showed. One gap remains. Errors
that `shutdown_store` itself returns come after the write, so they only reach stderr, and `stderr_report`
still ignores a failed write (`let _ = writeln!`), which after a hangup drops them.
Fix: send `shutdown_store` failures to a sink that survives the terminal, for example a fallback file under the
state directory, and make `stderr_report` return its write error to the caller.

## A word-wrap toggle made before a first open's load finishes can be overridden

The stored per-document word-wrap choice is applied on the first bind of a document that is still in the default mode. If the user toggles wrap off and back on before the load acknowledgement arrives, the document is back at the default, so the stored choice (off) replaces what the user just chose. Fix candidate: record "the user touched wrap" on the document instead of inferring it from the mode, and skip the restore when set.
