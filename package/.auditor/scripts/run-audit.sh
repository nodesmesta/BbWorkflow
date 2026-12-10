#!/usr/bin/env bash
set -euo pipefail

# Compatibility dispatcher: the installed Rust-backed CLI owns every workflow.
script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
action=run
if [[ $# -gt 0 && "$1" != -* ]]; then
  action="$1"
  shift
fi
if [[ "$action" == knowledge:sync && $# -gt 0 && "$1" != -* ]]; then
  run_dir="$1"
  shift
  set -- --run-dir "$run_dir" "$@"
fi

workspace="${AUDIT_HOME:-$HOME/.audit}"
config_file="$(cd -- "$script_dir/.." && pwd)/config.env"
if [[ -f "$config_file" ]]; then
  # shellcheck disable=SC1090
  source "$config_file"
  workspace="${AUDIT_HOME:-$workspace}"
fi

workflow_node="${AUDITOR_WORKFLOW_NODE:-$(command -v node || true)}"
workflow_cli="${AUDITOR_WORKFLOW_CLI:-}"
if [[ -z "$workflow_cli" ]]; then
  workflow_cli="$(command -v immunefy-workflow || true)"
fi
if [[ -n "$workflow_cli" && -f "$workflow_cli" && -n "$workflow_node" && -x "$workflow_node" ]]; then
  exec "$workflow_node" "$workflow_cli" "$action" --workspace "$workspace" "$@"
fi
if [[ -n "$workflow_cli" && -x "$workflow_cli" ]]; then
  exec "$workflow_cli" "$action" --workspace "$workspace" "$@"
fi

printf 'The Rust-backed Immunefy CLI is unavailable. Install immunefy-workflow and run setup first.\n' >&2
exit 1
