#!/usr/bin/env bash
set -euo pipefail

auditor_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
exec 8>"$auditor_dir/.register-codex.lock"
if ! flock -n 8; then
  printf '%s\n' 'Another Codex registration is already running.' >&2
  exit 1
fi
config_file="$auditor_dir/config.env"
refresh=0
if [[ $# -gt 1 ]]; then
  printf 'Usage: %s [--refresh]\n' "$0" >&2
  exit 2
fi
if [[ $# -eq 1 ]]; then
  if [[ "$1" != --refresh ]]; then printf 'Usage: %s [--refresh]\n' "$0" >&2; exit 2; fi
  refresh=1
fi
if [[ ! -f "$config_file" ]]; then
  printf 'Runtime configuration is missing; run .auditor/scripts/setup-runtime.sh first.\n' >&2
  exit 1
fi
source "$config_file"

codex_bin="${AUDITOR_CODEX_BIN:-codex}"
if [[ "$codex_bin" != */* ]]; then codex_bin="$(command -v -- "$codex_bin" || true)"; fi
if [[ -z "$codex_bin" || ! -x "$codex_bin" ]]; then
  printf 'Codex CLI is unavailable.\n' >&2
  exit 1
fi
for key in AUDITOR_KNOWLEDGE_CORPUS AUDITOR_KNOWLEDGE_INDEX_DB AUDITOR_KNOWLEDGE_RAG_SERVER AUDITOR_KNOWLEDGE_RAG_PYTHON AUDITOR_IMMUNEFI_MCP_DIR AUDITOR_IMMUNEFI_MCP_PYTHON; do
  if [[ -z "${!key:-}" ]]; then
    printf 'Missing %s in %s\n' "$key" "$config_file" >&2
    exit 1
  fi
done

codex_home="${CODEX_HOME:-$HOME/.codex}"
agents_dir="$codex_home/agents"
skills_dir="$codex_home/skills"
mkdir -p "$agents_dir" "$skills_dir"

install_agent() {
  local name="$1"
  local source="$auditor_dir/agents/$name.toml"
  local destination="$agents_dir/$name.toml"
  if [[ -e "$destination" ]]; then
    if cmp -s "$source" "$destination"; then return; fi
    if [[ $refresh -ne 1 ]]; then
      printf 'Existing Codex agent differs; rerun with --refresh to back it up and replace: %s\n' "$destination" >&2
      exit 1
    fi
    mv -- "$destination" "$destination.backup.$(date +%Y%m%dT%H%M%S%z)"
  fi
  install -m 600 "$source" "$destination"
}
install_agent immunefi-orchestrator
install_agent immunefi-scout
install_agent immunefi-audit-specialist

install_skill() {
  local name="$1"
  local source="$auditor_dir/skills/$name"
  local destination="$skills_dir/$name"
  if [[ -e "$destination" ]]; then
    if diff -qr "$source" "$destination" >/dev/null; then return; fi
    if [[ $refresh -ne 1 ]]; then
      printf 'Existing Codex skill differs; rerun with --refresh to back it up and replace: %s\n' "$destination" >&2
      exit 1
    fi
    mv -- "$destination" "$destination.backup.$(date +%Y%m%dT%H%M%S%z)"
  fi
  cp -R -- "$source" "$destination"
}
install_skill immunefi-bugbounty-audit
install_skill bug-bounty-judgement
install_skill brightdata-web-priority

if ! "$codex_bin" mcp get immunefi >/dev/null 2>&1; then
  "$codex_bin" mcp add immunefi \
    -- "$AUDITOR_IMMUNEFI_MCP_PYTHON" "$AUDITOR_IMMUNEFI_MCP_DIR/immunefi.py"
else
  printf '%s\n' 'MCP server immunefi already exists; left unchanged.'
fi

if ! "$codex_bin" mcp get knowledge-rag >/dev/null 2>&1; then
  "$codex_bin" mcp add knowledge-rag \
    --env "KNOWLEDGE_CORPUS_PATH=$AUDITOR_KNOWLEDGE_CORPUS" \
    --env "KNOWLEDGE_RAG_DB=$AUDITOR_KNOWLEDGE_INDEX_DB" \
    -- "$AUDITOR_KNOWLEDGE_RAG_PYTHON" "$AUDITOR_KNOWLEDGE_RAG_SERVER"
else
  printf '%s\n' 'MCP server knowledge-rag already exists; left unchanged.'
fi

audit_home="${AUDIT_HOME:-$(cd -- "$auditor_dir/.." && pwd)}"
printf 'Registered Immunefi workflow for workspace %s\n' "$audit_home"
printf 'Start a fresh Codex session to load newly registered servers, skill, and agents.\n'
