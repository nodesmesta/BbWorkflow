#!/usr/bin/env bash
set -euo pipefail

auditor_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
exec 8>"$auditor_dir/.setup.lock"
if ! flock -n 8; then
  printf '%s\n' 'Another Immunefy runtime setup is already running.' >&2
  exit 1
fi
config_file="$auditor_dir/config.env"
if [[ -f "$config_file" ]]; then source "$config_file"; fi
audit_home="${AUDIT_HOME:-$(cd -- "$auditor_dir/.." && pwd)}"

python_bin="${PYTHON:-$(command -v python3.11 || true)}"
if ! command -v uv >/dev/null 2>&1; then
  printf 'uv is required to provision the pinned Python environments.\n' >&2
  exit 1
fi
if [[ -z "$python_bin" || ! -x "$python_bin" ]]; then
  printf 'Python 3.11 is required. Set PYTHON to its executable path.\n' >&2
  exit 1
fi
if ! command -v git >/dev/null 2>&1; then
  printf 'git is required to fetch the pinned MCP source and Knowledge corpus.\n' >&2
  exit 1
fi
configured_codex="${AUDITOR_CODEX_BIN:-codex}"
if [[ "$configured_codex" == */* ]]; then
  codex_bin="$configured_codex"
else
  codex_bin="$(command -v -- "$configured_codex" || true)"
fi
if [[ -z "$codex_bin" || ! -x "$codex_bin" ]]; then
  printf 'Codex CLI is required. Configure AUDITOR_CODEX_BIN with its executable path.\n' >&2
  exit 1
fi

data_root="${AUDITOR_DATA_ROOT:-$audit_home/runtime}"
cache_root="${AUDITOR_CACHE_ROOT:-$audit_home/cache}"
mcp_dir="$data_root/sources/immunefi-mcp-server"
corpus="$data_root/knowledge/protocol-vulnerabilities-index"
mcp_commit="d29e6b3f202b0d7eb65f81dec1fe2cc64c848dd6"
mcp_url="https://github.com/infosec-us-team/Immunefi-MCP-Server-Unofficial.git"

mkdir -p "$audit_home/state" "$audit_home/protocols" "$data_root/sources" "$data_root/knowledge" "$data_root/venvs" "$cache_root"
if [[ ! -d "$mcp_dir/.git" ]]; then
  git clone "$mcp_url" "$mcp_dir"
  git -C "$mcp_dir" checkout --detach "$mcp_commit"
else
  if [[ "$(git -C "$mcp_dir" remote get-url origin)" != "$mcp_url" ]]; then
    printf 'Existing MCP source has an unexpected origin: %s\n' "$mcp_dir" >&2
    exit 1
  fi
  if [[ -n "$(git -C "$mcp_dir" status --porcelain --untracked-files=normal)" ]]; then
    printf 'Existing MCP source has local changes; refusing to modify it: %s\n' "$mcp_dir" >&2
    exit 1
  fi
fi
if [[ "$(git -C "$mcp_dir" rev-parse HEAD)" != "$mcp_commit" ]]; then
  printf 'Immunefi MCP source is not at pinned revision %s.\n' "$mcp_commit" >&2
  exit 1
fi

if [[ ! -d "$corpus/.git" ]]; then
  git clone --branch main --single-branch https://github.com/kadenzipfel/protocol-vulnerabilities-index.git "$corpus"
fi

mcp_venv="$data_root/venvs/immunefi-mcp"
rag_venv="$data_root/venvs/knowledge-rag"
audit_venv="$data_root/venvs/audit-tools"
uv venv "$mcp_venv" --python "$python_bin"
uv pip sync --python "$mcp_venv/bin/python" "$auditor_dir/dependencies/immunefi-mcp-requirements.lock"
uv venv "$rag_venv" --python "$python_bin"
uv pip sync --python "$rag_venv/bin/python" "$auditor_dir/providers/knowledge-rag/requirements.lock"
uv venv "$audit_venv" --python "$python_bin"
uv pip sync --python "$audit_venv/bin/python" "$auditor_dir/dependencies/audit-requirements.lock"

config_tmp="$config_file.tmp.$$"
if [[ -f "$config_file" ]]; then
  cp -p -- "$config_file" "$config_tmp"
else
  cp -- "$auditor_dir/config.env.example" "$config_tmp"
fi
append_default() {
  local key="$1" value="$2"
  local current="${!key-}"
  if [[ -z "$current" ]]; then printf '%s=%q\n' "$key" "$value" >> "$config_tmp"; fi
}
append_default AUDITOR_DATA_ROOT "$data_root"
append_default AUDIT_HOME "$audit_home"
append_default AUDITOR_CACHE_ROOT "$cache_root"
append_default AUDITOR_CODEX_BIN "$codex_bin"
append_default AUDITOR_AUDIT_TOOLS_BIN "$audit_venv/bin"
append_default AUDITOR_KNOWLEDGE_CORPUS "$corpus"
append_default AUDITOR_KNOWLEDGE_RAG_PYTHON "$rag_venv/bin/python"
append_default AUDITOR_KNOWLEDGE_INDEXER "$auditor_dir/providers/knowledge-rag/indexer.py"
append_default AUDITOR_KNOWLEDGE_RAG_SERVER "$auditor_dir/providers/knowledge-rag/server.py"
append_default AUDITOR_KNOWLEDGE_INDEX_DB "$cache_root/index.sqlite3"
append_default AUDITOR_IMMUNEFI_MCP_DIR "$mcp_dir"
append_default AUDITOR_IMMUNEFI_MCP_PYTHON "$mcp_venv/bin/python"
append_default AUDITOR_KNOWLEDGE_SYNC_SCRIPT "$auditor_dir/scripts/sync-knowledge-rag.sh"
chmod 600 "$config_tmp"
mv -T -- "$config_tmp" "$config_file"

"$auditor_dir/scripts/sync-knowledge-rag.sh"

printf '\nRuntime dependencies installed under %s\n' "$data_root"
printf 'Next: run %s/scripts/register-codex.sh to register MCP servers, skills, and agents.\n' "$auditor_dir"
