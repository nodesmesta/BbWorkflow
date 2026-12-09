#!/usr/bin/env bash
set -euo pipefail

if [[ $# -gt 0 ]]; then
  printf 'Usage: %s\n' "$0" >&2
  exit 2
fi

auditor_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
prompt_file="$auditor_dir/prompts/background-audit.md"
config_file="$auditor_dir/config.env"

if [[ -f "$config_file" ]]; then
  # This file is local operator configuration; keep it owned and writable only by its operator.
  source "$config_file"
fi

audit_home="${AUDIT_HOME:-$(cd -- "$auditor_dir/.." && pwd)}"

codex_bin="${AUDITOR_CODEX_BIN:-codex}"
knowledge_sync="${AUDITOR_KNOWLEDGE_SYNC_SCRIPT:-}"
state_dir="${AUDITOR_STATE_DIR:-$audit_home/state}"
audit_tools_bin="${AUDITOR_AUDIT_TOOLS_BIN:-}"

if [[ "$codex_bin" != */* ]]; then
  codex_bin="$(command -v -- "$codex_bin" || true)"
fi
if [[ -n "$audit_tools_bin" && -d "$audit_tools_bin" ]]; then
  export PATH="$audit_tools_bin:$PATH"
fi

mkdir -p -- "$state_dir"
exec 9>"$state_dir/.audit.lock"
if ! flock -n 9; then
  printf '%s\n' 'Skipped: another auditor run is still active.'
  exit 0
fi

run_dir="$state_dir/current"
mkdir -p -- "$run_dir"
find "$run_dir" -mindepth 1 -delete

if [[ -z "$codex_bin" || ! -x "$codex_bin" ]]; then
  printf 'Codex CLI is unavailable (configured value: %s).\n' "${AUDITOR_CODEX_BIN:-codex}" > "$run_dir/blocked.md"
  exit 1
fi
if [[ ! -f "$prompt_file" ]]; then
  printf 'Audit prompt is missing: %s\n' "$prompt_file" > "$run_dir/blocked.md"
  exit 1
fi
if [[ -z "$knowledge_sync" || ! -x "$knowledge_sync" ]]; then
  printf 'Set AUDITOR_KNOWLEDGE_SYNC_SCRIPT to an executable Knowledge preflight script.\n' > "$run_dir/blocked.md"
  exit 1
fi

if ! "$knowledge_sync" "$run_dir" > "$run_dir/knowledge-refresh.log" 2>&1; then
  {
    printf '# Audit blocked before Codex startup\n\n'
    printf 'Knowledge synchronization or index validation failed. See [knowledge-refresh.log](knowledge-refresh.log).\n'
  } > "$run_dir/blocked.md"
  exit 1
fi

audit_root_escaped="$(printf '%s' "$audit_home/protocols" | sed 's/[\\&|]/\\&/g')"
run_dir_escaped="$(printf '%s' "$run_dir" | sed 's/[\\&|]/\\&/g')"
auditor_dir_escaped="$(printf '%s' "$auditor_dir" | sed 's/[\\&|]/\\&/g')"
audit_home_escaped="$(printf '%s' "$audit_home" | sed 's/[\\&|]/\\&/g')"
set +e
sed "s|{{AUDIT_ROOT}}|$audit_root_escaped|g; s|{{RUN_DIR}}|$run_dir_escaped|g; s|{{AUDITOR_DIR}}|$auditor_dir_escaped|g; s|{{AUDIT_HOME}}|$audit_home_escaped|g" "$prompt_file" \
  | "$codex_bin" exec \
      -c sandbox_workspace_write.network_access=true \
      --skip-git-repo-check \
      --approve-for-me \
      --json \
      --cd "$audit_home" \
      --output-last-message "$run_dir/codex-final.md" \
      - > "$run_dir/codex-events.jsonl" 2>&1
status=$?
set -e

printf '%s\n' "$status" > "$run_dir/exit-status.txt"
if [[ $status -ne 0 && ! -f "$run_dir/blocked.md" ]]; then
  printf 'Codex exited with status %s. See codex-events.jsonl.\n' "$status" > "$run_dir/blocked.md"
fi
exit "$status"
