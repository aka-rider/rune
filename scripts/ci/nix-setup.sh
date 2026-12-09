#!/usr/bin/env bash
# Idempotent Nix bootstrap for the nightly flake build. It is separate from
# `setup.sh` on purpose: only `make ci-nightly` builds the flake, so `ci-basic`
# never pays for the install. Linux only: the forge has no macOS runner.
set -euo pipefail

nix_bin=/nix/var/nix/profiles/default/bin

if ! command -v nix >/dev/null && [ ! -x "$nix_bin/nix" ]; then
    # `--init none`: Docker runners have no systemd, so Nix runs without a daemon;
    # `sandbox = false`: they also cannot create the build sandbox's namespaces.
    curl --proto '=https' --tlsv1.2 -fsSL https://install.determinate.systems/nix |
        sh -s -- install linux --init none --no-confirm --extra-conf "sandbox = false"
fi

export PATH="$nix_bin:$PATH"
if [ -n "${GITHUB_PATH:-}" ]; then
    echo "$nix_bin" >>"$GITHUB_PATH"
fi
nix --version
