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
audit_home="${AUDIT_HOME:-$(cd -- "$auditor_dir/.." && pwd)}"

codex_bin="${AUDITOR_CODEX_BIN:-codex}"
if [[ "$codex_bin" != */* ]]; then codex_bin="$(command -v -- "$codex_bin" || true)"; fi
if [[ -z "$codex_bin" || ! -x "$codex_bin" ]]; then
  printf 'Codex CLI is unavailable.\n' >&2
  exit 1
fi
if ! command -v python3 >/dev/null 2>&1; then
  printf 'python3 is required to reconcile MCP registration.\n' >&2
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

escaped_auditor_dir="$(printf '%s' "$auditor_dir" | sed 's/[\\&|]/\\&/g')"
escaped_audit_home="$(printf '%s' "$audit_home" | sed 's/[\\&|]/\\&/g')"
render_template() {
  sed -e "s|{{AUDITOR_DIR}}|$escaped_auditor_dir|g" \
      -e "s|{{AUDIT_HOME}}|$escaped_audit_home|g" "$1"
}
render_tree() {
  local root="$1" file
  while IFS= read -r -d '' file; do
    sed -i \
      -e "s|{{AUDITOR_DIR}}|$escaped_auditor_dir|g" \
      -e "s|{{AUDIT_HOME}}|$escaped_audit_home|g" \
      "$file"
  done < <(find "$root" -type f \( -name '*.md' -o -name '*.toml' \) -print0)
}

temp_paths=()
cleanup_temps() {
  local path
  for path in "${temp_paths[@]:-}"; do
    [[ -n "$path" ]] && rm -rf -- "$path"
  done
}
trap cleanup_temps EXIT

install_agent() {
  local name="$1"
  local source="$auditor_dir/agents/$name.toml"
  local destination="$agents_dir/$name.toml"
  local staged
  staged="$(mktemp "$agents_dir/.$name.XXXXXX")"
  temp_paths+=("$staged")
  render_template "$source" > "$staged"
  chmod 600 -- "$staged"
  if [[ -e "$destination" ]]; then
    if cmp -s "$staged" "$destination"; then return; fi
    if [[ $refresh -ne 1 ]]; then
      printf 'Existing Codex agent differs; rerun with --refresh to back it up and replace: %s\n' "$destination" >&2
      exit 1
    fi
    mv -- "$destination" "$destination.backup.$(date +%Y%m%dT%H%M%S%z)"
  fi
  mv -T -- "$staged" "$destination"
}
install_agent immunefi-orchestrator
install_agent immunefi-scout
install_agent immunefi-audit-specialist

install_skill() {
  local name="$1"
  local source="$auditor_dir/skills/$name"
  local destination="$skills_dir/$name"
  local staged
  staged="$(mktemp -d "$skills_dir/.$name.XXXXXX")"
  temp_paths+=("$staged")
  cp -R -- "$source/." "$staged/"
  render_tree "$staged"
  if [[ -e "$destination" ]]; then
    if diff -qr "$staged" "$destination" >/dev/null; then return; fi
    if [[ $refresh -ne 1 ]]; then
      printf 'Existing Codex skill differs; rerun with --refresh to back it up and replace: %s\n' "$destination" >&2
      exit 1
    fi
    mv -- "$destination" "$destination.backup.$(date +%Y%m%dT%H%M%S%z)"
  fi
  mv -T -- "$staged" "$destination"
}
install_skill immunefi-bugbounty-audit
install_skill bug-bounty-judgement
install_skill brightdata-web-priority

json_list() {
  python3 -c 'import json, sys; print(json.dumps(sys.argv[1:]))' "$@"
}

json_env() {
  python3 -c 'import json, sys; print(json.dumps(dict(item.split("=", 1) for item in sys.argv[1:])))' "$@"
}

mcp_is_current() {
  local name="$1" command="$2" args_json="$3" env_json="$4"
  local current
  current="$("$codex_bin" mcp get "$name" --json 2>/dev/null)" || return 1
  MCP_CURRENT_JSON="$current" python3 - "$command" "$args_json" "$env_json" <<'PY'
import json
import os
import sys

try:
    data = json.loads(os.environ["MCP_CURRENT_JSON"])
except (KeyError, ValueError):
    raise SystemExit(1)
transport = data.get("transport") or {}
if data.get("enabled") is False or transport.get("type") != "stdio":
    raise SystemExit(1)
if transport.get("command") != sys.argv[1]:
    raise SystemExit(1)
if list(transport.get("args") or []) != json.loads(sys.argv[2]):
    raise SystemExit(1)
actual_env = transport.get("env") or {}
for key, value in json.loads(sys.argv[3]).items():
    if actual_env.get(key) != value:
        raise SystemExit(1)
raise SystemExit(0)
PY
}

backup_codex_config() {
  local config="$codex_home/config.toml"
  if [[ "${config_backed_up:-0}" -eq 1 ]]; then return 0; fi
  if [[ ! -f "$config" ]]; then return 0; fi
  local backup="$config.backup.$(date +%Y%m%dT%H%M%S%z).$$"
  cp -p -- "$config" "$backup"
  chmod 600 -- "$backup"
  config_backed_up=1
  printf 'Backed up Codex config to %s\n' "$backup"
}

register_mcp() {
  local name="$1" command="$2" args_json="$3" env_json="$4"
  shift 4
  if mcp_is_current "$name" "$command" "$args_json" "$env_json"; then
    printf 'MCP server %s is current; left unchanged.\n' "$name"
    return 0
  fi
  if "$codex_bin" mcp get "$name" >/dev/null 2>&1; then
    backup_codex_config
    "$codex_bin" mcp remove "$name"
    printf 'Removed stale MCP server %s for re-registration.\n' "$name"
  fi
  "$codex_bin" mcp add "$name" "$@"
  if ! mcp_is_current "$name" "$command" "$args_json" "$env_json"; then
    printf 'MCP server %s did not register with the expected configuration.\n' "$name" >&2
    exit 1
  fi
  printf 'Registered MCP server %s.\n' "$name"
}

immunefi_args_json="$(json_list "$AUDITOR_IMMUNEFI_MCP_DIR/immunefi.py")"
register_mcp immunefi "$AUDITOR_IMMUNEFI_MCP_PYTHON" "$immunefi_args_json" '{}' \
  -- "$AUDITOR_IMMUNEFI_MCP_PYTHON" "$AUDITOR_IMMUNEFI_MCP_DIR/immunefi.py"

knowledge_env=(
  "KNOWLEDGE_CORPUS_PATH=$AUDITOR_KNOWLEDGE_CORPUS"
  "KNOWLEDGE_RAG_DB=$AUDITOR_KNOWLEDGE_INDEX_DB"
)
knowledge_args_json="$(json_list "$AUDITOR_KNOWLEDGE_RAG_SERVER")"
knowledge_env_json="$(json_env "${knowledge_env[@]}")"
register_mcp knowledge-rag "$AUDITOR_KNOWLEDGE_RAG_PYTHON" "$knowledge_args_json" "$knowledge_env_json" \
  --env "${knowledge_env[0]}" --env "${knowledge_env[1]}" \
  -- "$AUDITOR_KNOWLEDGE_RAG_PYTHON" "$AUDITOR_KNOWLEDGE_RAG_SERVER"

printf 'Registered Immunefi workflow for workspace %s\n' "$audit_home"
printf 'Start a fresh Codex session to load newly registered servers, skill, and agents.\n'
