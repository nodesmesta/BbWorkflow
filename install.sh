#!/usr/bin/env bash
set -euo pipefail

package_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
if [[ $# -gt 1 ]]; then
  printf 'Usage: %s [audit-workspace]\n' "$0" >&2
  exit 2
fi

workspace="${1:-${AUDIT_HOME:-$HOME/.audit}}"
if [[ "$workspace" == "~" ]]; then
  workspace="$HOME"
elif [[ "$workspace" == "~/"* ]]; then
  workspace="$HOME/${workspace#~/}"
fi

cd -- "$package_root/rust"
exec cargo run --quiet --manifest-path "$package_root/rust/Cargo.toml" -- \
  package:install --package-root "$package_root" --workspace "$workspace"
