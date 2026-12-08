#!/usr/bin/env bash
set -euo pipefail

package_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
payload="$package_root/package/.auditor"

if [[ $# -ne 1 ]]; then
  printf 'Usage: %s /path/to/target-repository\n' "$0" >&2
  exit 2
fi

target="$(cd -- "$1" && pwd)"
destination="$target/.auditor"
if [[ ! -d "$payload" ]]; then
  printf 'Package payload is missing: %s\n' "$payload" >&2
  exit 1
fi
if [[ -e "$destination" ]]; then
  printf 'Refusing to overwrite existing path: %s\n' "$destination" >&2
  exit 1
fi

staging="$target/.auditor.installing.$$"
cleanup() { rm -rf -- "$staging"; }
trap cleanup EXIT
mkdir -m 700 -- "$staging"
cp -R -- "$payload/." "$staging/"
chmod 700 "$staging/scripts/"*.sh

escape_sed_replacement() {
  printf '%s' "$1" | sed 's/[\\&|]/\\&/g'
}
auditor_replacement="$(escape_sed_replacement "$destination")"
repo_replacement="$(escape_sed_replacement "$target")"
while IFS= read -r -d '' file; do
  sed -i \
    -e "s|{{AUDITOR_DIR}}|$auditor_replacement|g" \
    -e "s|{{REPO_ROOT}}|$repo_replacement|g" \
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
printf 'Installed workflow to %s\n' "$destination"
