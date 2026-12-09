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

## A tab's recorded file identity goes stale when another program replaces the file

Each open tab records the device and inode of its file when its read lands, at launch, and after each of rune's own
saves (`Document::record_file_id`). The hard-link check on open compares a new read against those records, so it needs
no stat. When another program replaces an open file on disk (an atomic save by another editor, `git checkout`), the
tab keeps the old inode. Opening a second path that is a hard link of the old inode then switches to that tab even
though the tab's path now names a different file. Fix candidate: refresh the record from the probe, which already
re-reads the disk, by adding the identity to the probe result.
