#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
mkdir -p "$repo_root/.build-cache/cargo-home" "$repo_root/.build-cache/rustup-home" "$repo_root/.build-cache/target"

if ! command -v docker >/dev/null 2>&1; then
  printf 'Docker is required to build the Linux x64 release binary on the supported Ubuntu 24.04 baseline.\n' >&2
  exit 1
fi

docker run --rm --platform linux/amd64 \
  --volume "$repo_root:/src" \
  --volume "$repo_root/.build-cache:/build-cache" \
  --workdir /src \
  ubuntu:24.04 \
  bash -euc '
    export DEBIAN_FRONTEND=noninteractive
    export CARGO_HOME=/build-cache/cargo-home
    export RUSTUP_HOME=/build-cache/rustup-home
    export CARGO_TARGET_DIR=/build-cache/target
    apt-get update
    apt-get install -y --no-install-recommends build-essential ca-certificates curl pkg-config
    curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    export PATH="$CARGO_HOME/bin:$PATH"
    cargo build --release --locked --manifest-path /src/rust/Cargo.toml
    strip --strip-unneeded "$CARGO_TARGET_DIR/release/immunefy-workflow"
    install -D -m 0755 "$CARGO_TARGET_DIR/release/immunefy-workflow" /src/prebuilt/linux-x64/immunefy-workflow
  '

printf 'Built prebuilt/linux-x64/immunefy-workflow using Ubuntu 24.04.\n'
