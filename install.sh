#!/usr/bin/env bash
set -euo pipefail

package_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
payload="$package_root/package/.auditor"
workspace="${1:-${AUDIT_HOME:-$HOME/.audit}}"
mkdir -p -- "$workspace"
workspace="$(cd -- "$workspace" && pwd)"
destination="$workspace/.auditor"

if [[ ! -d "$payload" ]]; then
  printf 'Package payload is missing: %s\n' "$payload" >&2
  exit 1
fi
if [[ -e "$destination" ]]; then
  printf 'Refusing to overwrite existing installation: %s\n' "$destination" >&2
  exit 1
fi

staging="$workspace/.auditor.installing.$$"
cleanup() { rm -rf -- "$staging"; }
trap cleanup EXIT
mkdir -m 700 -- "$staging"

copy_payload() {
  local source="$1" target="$2" relative path count=0
  if git -C "$package_root" rev-parse --git-dir >/dev/null 2>&1; then
    # Ship only files tracked by git; local runtime files are never installed.
    while IFS= read -r -d '' path; do
      relative="${path#package/.auditor/}"
      [[ -f "$package_root/$path" ]] || continue
      mkdir -p -- "$target/$(dirname -- "$relative")"
      cp -p -- "$package_root/$path" "$target/$relative"
      count=$((count + 1))
    done < <(git -C "$package_root" ls-files -z --cached -- package/.auditor)
    if [[ $count -eq 0 ]]; then
      printf 'No tracked payload files found under package/.auditor; refusing to install an empty payload.\n' >&2
      return 1
    fi
    return 0
  fi
  cp -R -- "$source/." "$target/"
  find "$target" -type d -name '__pycache__' -prune -exec rm -rf -- {} +
  find "$target" -type f \( -name '*.pyc' -o -name '*.pyo' -o -name 'config.env' -o -name '.setup.lock' -o -name '.register-codex.lock' -o -name '.package-manifest.tsv' -o -name '*.tmp.*' \) -delete
  rm -rf -- "$target/runs"
}

copy_payload "$payload" "$staging"
chmod 700 "$staging/scripts/"*.sh "$staging/scripts/"*.py

escape_sed_replacement() { printf '%s' "$1" | sed 's/[\\&|]/\\&/g'; }
auditor_replacement="$(escape_sed_replacement "$destination")"
workspace_replacement="$(escape_sed_replacement "$workspace")"
while IFS= read -r -d '' file; do
  relative="${file#"$staging"/}"
  case "$relative" in
    agents/*|skills/*|prompts/*) continue ;;
  esac
  sed -i \
    -e "s|{{AUDITOR_DIR}}|$auditor_replacement|g" \
    -e "s|{{AUDIT_HOME}}|$workspace_replacement|g" \
    "$file"
done < <(find "$staging" -type f \( -name '*.md' -o -name '*.toml' \) -print0)

manifest="$staging/.package-manifest.tsv"
printf 'version\t%s\n' "$(cat "$package_root/VERSION")" > "$manifest"
while IFS= read -r -d '' file; do
  relative="${file#"$staging"/}"
  digest="$(sha256sum -- "$file" | cut -d ' ' -f1)"
  printf '%s\t%s\n' "$digest" "$relative" >> "$manifest"
done < <(find "$staging" -type f ! -name '.package-manifest.tsv' -print0 | sort -z)
chmod 600 "$manifest"

mv -Tn -- "$staging" "$destination"
if [[ -e "$staging" ]]; then
  printf 'Refusing to overwrite path created during installation: %s\n' "$destination" >&2
  exit 1
fi
trap - EXIT
mkdir -p -- "$workspace/protocols" "$workspace/state"
printf 'Installed audit workspace at %s\n' "$workspace"
printf 'Next: run %s/scripts/setup-runtime.sh\n' "$destination"
