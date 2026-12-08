#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 ]]; then
  printf 'Usage: %s /path/to/target-repository\n' "$0" >&2
  exit 2
fi

repo_root="$(cd -- "$1" && pwd)"
auditor_dir="$repo_root/.auditor"
unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
repo_hash="$(printf '%s' "$repo_root" | sha256sum | cut -c1-8)"
unit_base="immunefy-audit-$repo_hash"
service_unit="$unit_dir/$unit_base.service"
timer_unit="$unit_dir/$unit_base.timer"

if [[ ! -x "$auditor_dir/scripts/run-audit.sh" ]]; then
  printf 'Installed runner not found under %s\n' "$auditor_dir" >&2
  exit 1
fi
if [[ -e "$service_unit" || -e "$timer_unit" ]]; then
  printf 'Refusing to replace an existing timer unit for this repository: %s\n' "$unit_base" >&2
  exit 1
fi

mkdir -p -- "$unit_dir"
service_tmp="$service_unit.tmp.$$"
timer_tmp="$timer_unit.tmp.$$"
cleanup() { rm -f -- "$service_tmp" "$timer_tmp"; }
trap cleanup EXIT

repo_escaped="$(printf '%s' "$repo_root" | sed 's/\\/\\\\/g; s/"/\\"/g')"
cat > "$service_tmp" <<EOF
[Unit]
Description=Run one scoped Immunefy audit for $repo_escaped

[Service]
Type=oneshot
WorkingDirectory="$repo_escaped"
ExecStart="$auditor_dir/scripts/run-audit.sh" "$repo_escaped"
TimeoutStartSec=4h
EOF

sed "s/^Unit=immunefy-audit\.service$/Unit=$unit_base.service/" \
  "$auditor_dir/systemd/immunefy-audit.timer" > "$timer_tmp"
mv -Tn -- "$service_tmp" "$service_unit"
if [[ -e "$service_tmp" ]]; then
  printf 'Refusing to overwrite a service unit created during installation.\n' >&2
  exit 1
fi
mv -Tn -- "$timer_tmp" "$timer_unit"
if [[ -e "$timer_tmp" ]]; then
  rm -f -- "$service_unit"
  printf 'Refusing to overwrite a timer unit created during installation.\n' >&2
  exit 1
fi
trap - EXIT

systemctl --user daemon-reload
systemctl --user enable --now "$unit_base.timer"
printf 'Enabled continuous serial timer (5-minute cooldown): %s\n' "$unit_base.timer"
