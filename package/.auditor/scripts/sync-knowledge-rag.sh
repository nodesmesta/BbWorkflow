#!/usr/bin/env bash
set -euo pipefail

auditor_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
audit_home="${AUDIT_HOME:-$(cd -- "$auditor_dir/.." && pwd)}"
config_file="$auditor_dir/config.env"
env_corpus="${AUDITOR_KNOWLEDGE_CORPUS:-}"
env_python="${AUDITOR_KNOWLEDGE_RAG_PYTHON:-}"
env_indexer="${AUDITOR_KNOWLEDGE_INDEXER:-}"
if [[ -f "$config_file" ]]; then source "$config_file"; fi
AUDITOR_KNOWLEDGE_CORPUS="${env_corpus:-${AUDITOR_KNOWLEDGE_CORPUS:-}}"
AUDITOR_KNOWLEDGE_RAG_PYTHON="${env_python:-${AUDITOR_KNOWLEDGE_RAG_PYTHON:-}}"
AUDITOR_KNOWLEDGE_INDEXER="${env_indexer:-${AUDITOR_KNOWLEDGE_INDEXER:-}}"

corpus="${AUDITOR_KNOWLEDGE_CORPUS:-}"
python_bin="${AUDITOR_KNOWLEDGE_RAG_PYTHON:-}"
indexer="${AUDITOR_KNOWLEDGE_INDEXER:-$auditor_dir/providers/knowledge-rag/indexer.py}"
index_db="${AUDITOR_KNOWLEDGE_INDEX_DB:-$audit_home/cache/index.sqlite3}"
run_dir="${1:-}"
expected_url="https://github.com/kadenzipfel/protocol-vulnerabilities-index.git"

if [[ -z "$corpus" || ! -d "$corpus/.git" ]]; then
  printf 'Knowledge corpus checkout is missing; configure AUDITOR_KNOWLEDGE_CORPUS.\n' >&2
  exit 1
fi
if [[ -z "$python_bin" || ! -x "$python_bin" || ! -f "$indexer" ]]; then
  printf 'Knowledge RAG runtime is missing; run .auditor/scripts/setup-runtime.sh.\n' >&2
  exit 1
fi

remote_url="$(git -C "$corpus" remote get-url origin)"
if [[ "$remote_url" != "$expected_url" && "$remote_url" != "https://github.com/kadenzipfel/protocol-vulnerabilities-index" && "$remote_url" != "git@github.com:kadenzipfel/protocol-vulnerabilities-index.git" ]]; then
  printf 'Unexpected Knowledge corpus origin: %s\n' "$remote_url" >&2
  exit 1
fi
if [[ -n "$(git -C "$corpus" status --porcelain --untracked-files=normal)" ]]; then
  printf 'Knowledge corpus has local changes; refusing to update over them.\n' >&2
  exit 1
fi
if [[ "$(git -C "$corpus" branch --show-current)" != main ]]; then
  printf 'Knowledge corpus must be on branch main.\n' >&2
  exit 1
fi

git -C "$corpus" fetch --prune origin
git -C "$corpus" merge --ff-only origin/main
head="$(git -C "$corpus" rev-parse HEAD)"
upstream_head="$(git -C "$corpus" rev-parse origin/main)"
if [[ "$head" != "$upstream_head" ]]; then
  printf 'Knowledge corpus HEAD does not match origin/main.\n' >&2
  exit 1
fi

checked_at="$(date -u '+%Y-%m-%dT%H:%M:%SZ')"
head_date="$(git -C "$corpus" show -s --format='%cI' HEAD)"
content_commit="$(git -C "$corpus" log -1 --format='%H' HEAD -- categories data/findings/protocols)"
content_date="$(git -C "$corpus" log -1 --format='%cI' HEAD -- categories data/findings/protocols)"
index_output="$(KNOWLEDGE_RAG_DB="$index_db" "$python_bin" "$indexer" build --corpus "$corpus")"
if [[ "$index_output" != *'Knowledge RAG index is current:'* && "$index_output" != *'Built '* ]]; then
  printf 'Indexer did not confirm a current or rebuilt index.\n%s\n' "$index_output" >&2
  exit 1
fi

if [[ -n "$run_dir" ]]; then
  mkdir -p -- "$run_dir"
  cat > "$run_dir/knowledge-source-status.md" <<EOF
# Knowledge source status

- Checked at: $checked_at
- Upstream: $remote_url (origin/main)
- Local HEAD: $head
- Upstream HEAD: $upstream_head
- HEAD commit date: $head_date
- Latest corpus-content commit: $content_commit ($content_date)
- Source sync: verified
- RAG index: verified against the synced corpus fingerprint
- Indexer: ${index_output//$'\n'/; }

The corpus is historical reference material. An old content date alone does not mean the synchronized index is stale. Current program rules and target-code evidence remain authoritative.
EOF
fi

printf 'Knowledge source synced at %s\n' "$checked_at"
printf 'Source commit: %s (%s)\n' "$head" "$head_date"
printf 'Latest corpus-content commit: %s (%s)\n' "$content_commit" "$content_date"
printf '%s\n' "$index_output"
