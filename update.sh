#!/usr/bin/env bash
set -euo pipefail

package_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
if [[ $# -ne 1 ]]; then
  printf 'Usage: %s /path/to/installed-repository\n' "$0" >&2
  exit 2
fi
exec python3 "$package_root/package-manager.py" update "$package_root" "$1"
