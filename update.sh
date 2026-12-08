#!/usr/bin/env bash
set -euo pipefail

package_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
if [[ $# -gt 1 ]]; then
  printf 'Usage: %s [audit-workspace]\n' "$0" >&2
  exit 2
fi
workspace="${1:-${AUDIT_HOME:-$HOME/.audit}}"
exec python3 "$package_root/package-manager.py" update "$package_root" "$workspace"
