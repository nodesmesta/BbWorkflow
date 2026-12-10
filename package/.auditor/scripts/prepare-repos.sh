#!/usr/bin/env bash
# Legacy direct repository helper. New workflows prepare repositories through Laravel Rust.
set -euo pipefail

usage() {
  printf 'Usage: %s <protocol-dir>\n' "$0" >&2
  printf 'Reads <protocol-dir>/scope/repos.tsv and writes <protocol-dir>/repos/<slug>/.\n' >&2
}

if [[ $# -ne 1 ]]; then
  usage
  exit 2
fi
if ! protocol_dir="$(cd -- "$1" 2>/dev/null && pwd)"; then
  printf 'Protocol directory not found: %s\n' "$1" >&2
  exit 1
fi

repos_tsv="$protocol_dir/scope/repos.tsv"
repos_dir="$protocol_dir/repos"
lock_file="$protocol_dir/scope/.prepare.lock"

if [[ ! -f "$repos_tsv" ]]; then
  printf 'Missing repository manifest: %s\n' "$repos_tsv" >&2
  exit 1
fi
if ! command -v git >/dev/null 2>&1; then
  printf 'git is required to prepare repositories.\n' >&2
  exit 1
fi

mkdir -p -- "$repos_dir" "$protocol_dir/scope"
exec 9>"$lock_file"
if ! flock -n 9; then
  printf '%s\n' 'Another repository preparation is already running.' >&2
  exit 1
fi

export GIT_TERMINAL_PROMPT=0

trim() {
  local value="$1"
  value="${value#"${value%%[![:space:]]*}"}"
  value="${value%"${value##*[![:space:]]}"}"
  printf '%s' "$value"
}

valid_slug() {
  [[ "$1" =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]]
}

is_remote_url() {
  [[ "$1" == *"://"* || "$1" =~ ^[^/]+@[^/]+: ]]
}

resolve_commit() {
  local dir="$1" revision="$2" commit
  if commit="$(git -C "$dir" rev-parse --verify --quiet "${revision}^{commit}")"; then
    printf '%s\n' "$commit"
    return 0
  fi
  if commit="$(git -C "$dir" rev-parse --verify --quiet "origin/${revision}^{commit}")"; then
    printf '%s\n' "$commit"
    return 0
  fi
  git -C "$dir" fetch --filter=blob:none --prune origin "$revision" >/dev/null 2>&1 || true
  if commit="$(git -C "$dir" rev-parse --verify --quiet "${revision}^{commit}")"; then
    printf '%s\n' "$commit"
    return 0
  fi
  if commit="$(git -C "$dir" rev-parse --verify --quiet "FETCH_HEAD^{commit}")"; then
    printf '%s\n' "$commit"
    return 0
  fi
  return 1
}

apply_sparse() {
  local dir="$1" sparse="$2"
  if [[ -z "$sparse" ]]; then
    git -C "$dir" sparse-checkout disable >/dev/null 2>&1 || true
    return 0
  fi
  local -a paths=()
  local raw item
  IFS=',' read -r -a raw <<< "$sparse"
  for item in "${raw[@]}"; do
    item="$(trim "$item")"
    item="${item#/}"
    if [[ -n "$item" ]]; then
      paths+=("$item")
    fi
  done
  if [[ ${#paths[@]} -eq 0 ]]; then
    git -C "$dir" sparse-checkout disable >/dev/null 2>&1 || true
    return 0
  fi
  git -C "$dir" sparse-checkout init --no-cone
  git -C "$dir" sparse-checkout set --no-cone "${paths[@]}"
}

clone_repo() {
  local slug="$1" url="$2"
  local destination="$repos_dir/$slug"
  local staging="$repos_dir/.$slug.tmp.$$"

  rm -rf -- "$staging"
  if ! git clone --filter=blob:none --no-checkout -- "$url" "$staging"; then
    rm -rf -- "$staging"
    return 1
  fi
  if ! mv -Tn -- "$staging" "$destination"; then
    rm -rf -- "$staging"
    return 1
  fi
}

refresh_repo() {
  local slug="$1" url="$2" revision="$3" sparse="$4"
  local dir="$repos_dir/$slug"
  local origin
  origin="$(git -C "$dir" remote get-url origin 2>/dev/null || true)"
  if [[ "$origin" != "$url" ]]; then
    printf 'Repository origin mismatch for %s: expected %s, found %s\n' "$slug" "$url" "$origin" >&2
    return 1
  fi
  if [[ -n "$(git -C "$dir" status --porcelain --untracked-files=normal)" ]]; then
    printf 'Repository has local changes; refusing to update: %s\n' "$dir" >&2
    return 1
  fi
  if ! git -C "$dir" fetch --filter=blob:none --prune origin; then
    printf 'Failed to fetch %s\n' "$slug" >&2
    return 1
  fi
  apply_sparse "$dir" "$sparse"
  local commit
  if ! commit="$(resolve_commit "$dir" "$revision")"; then
    printf 'Revision not found for %s: %s\n' "$slug" "$revision" >&2
    return 1
  fi
  git -C "$dir" checkout --detach --quiet "$commit"
  local head
  head="$(git -C "$dir" rev-parse HEAD)"
  if [[ "$head" != "$commit" ]]; then
    printf 'HEAD mismatch for %s: expected %s, found %s\n' "$slug" "$commit" "$head" >&2
    return 1
  fi
  printf '%s\t%s\t%s\n' "$slug" "$url" "$head"
}

prepare_repo() {
  local slug="$1" url="$2" revision="$3" sparse="$4"
  local dir="$repos_dir/$slug"
  local commit head

  if [[ -e "$dir" && ! -d "$dir/.git" ]]; then
    printf 'Existing path is not a git checkout: %s\n' "$dir" >&2
    return 1
  fi

  if [[ -d "$dir/.git" ]]; then
    refresh_repo "$slug" "$url" "$revision" "$sparse"
    return
  fi

  if ! clone_repo "$slug" "$url"; then
    printf 'Failed to clone %s (%s)\n' "$slug" "$url" >&2
    return 1
  fi

  if ! commit="$(resolve_commit "$dir" "$revision")"; then
    printf 'Revision not found for %s: %s\n' "$slug" "$revision" >&2
    return 1
  fi
  apply_sparse "$dir" "$sparse"
  git -C "$dir" checkout --detach --quiet "$commit"
  head="$(git -C "$dir" rev-parse HEAD)"
  if [[ "$head" != "$commit" ]]; then
    printf 'HEAD mismatch for %s: expected %s, found %s\n' "$slug" "$commit" "$head" >&2
    return 1
  fi
  if [[ -f "$dir/.gitmodules" ]]; then
    if [[ "${AUDITOR_PREPARE_SUBMODULES:-0}" == "1" ]]; then
      git -C "$dir" submodule update --init --recursive --depth 1
    else
      printf 'Note: %s has submodules; set AUDITOR_PREPARE_SUBMODULES=1 to initialize them.\n' "$slug" >&2
    fi
  fi
  printf '%s\t%s\t%s\n' "$slug" "$url" "$head"
}

tmp_lock="$protocol_dir/scope/repos.lock.tsv.tmp.$$"
: > "$tmp_lock"
cleanup() { rm -f -- "$tmp_lock"; }
trap cleanup EXIT

count=0
failures=0
while IFS=$'\t' read -r slug url revision sparse status extra || [[ -n "${slug:-}" ]]; do
  [[ -z "${slug:-}" ]] && continue
  [[ "$slug" == "slug" && "$url" == "url" ]] && continue
  slug="$(trim "$slug")"
  url="$(trim "${url:-}")"
  revision="$(trim "${revision:-}")"
  sparse="$(trim "${sparse:-}")"
  status="$(trim "${status:-}")"

  if [[ -n "${extra:-}" ]]; then
    printf 'Ignoring extra columns for repository row: %s\n' "$slug" >&2
  fi
  if ! valid_slug "$slug"; then
    printf 'Invalid repository slug: %s\n' "$slug" >&2
    failures=$((failures + 1))
    continue
  fi
  if [[ -z "$url" || -z "$revision" ]]; then
    printf 'Repository row is missing url or revision: %s\n' "$slug" >&2
    failures=$((failures + 1))
    continue
  fi
  if ! is_remote_url "$url" && [[ "$url" != /* ]]; then
    url="$protocol_dir/$url"
  fi
  if ! is_remote_url "$url" && [[ ! -e "$url" ]]; then
    printf 'Local repository path not found for %s: %s\n' "$slug" "$url" >&2
    failures=$((failures + 1))
    continue
  fi
  if [[ "$status" != "verified" ]]; then
    printf 'Refusing to clone non-verified repository row: %s (%s)\n' "$slug" "$status" >&2
    failures=$((failures + 1))
    continue
  fi

  if result="$(prepare_repo "$slug" "$url" "$revision" "$sparse")"; then
    printf '%s\n' "$result" >> "$tmp_lock"
    count=$((count + 1))
    printf 'Prepared %s at %s\n' "$slug" "$(printf '%s' "$result" | cut -f3)"
  else
    failures=$((failures + 1))
  fi
done < "$repos_tsv"

if [[ $failures -gt 0 ]]; then
  printf 'Prepared %d repositories; %d failed. Lock file not replaced.\n' "$count" "$failures" >&2
  exit 1
fi

mv -T -- "$tmp_lock" "$protocol_dir/scope/repos.lock.tsv"
trap - EXIT
printf 'Prepared %d repositories under %s\n' "$count" "$repos_dir"
