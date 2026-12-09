#!/usr/bin/env bash
# Idempotent Nix bootstrap for the nightly flake build. It is separate from
# `setup.sh` on purpose: only `make ci-nightly` builds the flake, so `ci-basic`
# never pays for the install. Linux only: the forge has no macOS runner.
set -euo pipefail

nix_bin=/nix/var/nix/profiles/default/bin
installer_url=https://install.determinate.systems/nix/tag/v3.24.5
installer_sha256=666e0acd6f3380611220492d2c6bfb470ca31fdc2077a72a102526bf2a122009

if ! command -v nix >/dev/null && [ ! -x "$nix_bin/nix" ]; then
    installer=$(mktemp)
    trap 'rm -f "$installer"' EXIT
    curl --proto '=https' --tlsv1.2 -fsSL -o "$installer" "$installer_url"
    echo "$installer_sha256  $installer" | sha256sum --check
    # `--init none`: Docker runners have no systemd, so Nix runs without a daemon;
    # `sandbox = false`: they also cannot create the build sandbox's namespaces.
    sh "$installer" install linux --init none --no-confirm --extra-conf "sandbox = false"
fi

export PATH="$nix_bin:$PATH"
if [ -n "${GITHUB_PATH:-}" ]; then
    echo "$nix_bin" >>"$GITHUB_PATH"
fi
nix --version
