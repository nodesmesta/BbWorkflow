#!/usr/bin/env bash
set -euo pipefail

auditor_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
audit_home="${AUDIT_HOME:-$(cd -- "$auditor_dir/.." && pwd)}"
unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
service_unit="$unit_dir/immunefy-audit.service"
timer_unit="$unit_dir/immunefy-audit.timer"

if [[ $# -ne 0 ]]; then
  printf 'Usage: %s\n' "$0" >&2
  exit 2
fi
if [[ ! -x "$auditor_dir/scripts/run-audit.sh" ]]; then
  printf 'Installed runner not found under %s\n' "$auditor_dir" >&2
  exit 1
fi
if [[ ! -f "$auditor_dir/config.env" ]]; then
  printf 'Runtime configuration is missing; run setup-runtime.sh first.\n' >&2
  exit 1
fi
if [[ -e "$service_unit" || -e "$timer_unit" ]]; then
  printf 'Refusing to replace existing user units: immunefy-audit.service/timer\n' >&2
  exit 1
fi

mkdir -p -- "$unit_dir"
service_tmp="$service_unit.tmp.$$"
timer_tmp="$timer_unit.tmp.$$"
cleanup() { rm -f -- "$service_tmp" "$timer_tmp"; }
trap cleanup EXIT

escape_systemd() { printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'; }
home_escaped="$(escape_systemd "$audit_home")"
auditor_escaped="$(escape_systemd "$auditor_dir")"
cat > "$service_tmp" <<EOF
[Unit]
Description=Run the next scoped Immunefy audit

[Service]
Type=oneshot
WorkingDirectory="$home_escaped"
Environment="AUDIT_HOME=$home_escaped"
EnvironmentFile="$auditor_escaped/config.env"
ExecStart="$auditor_escaped/scripts/run-audit.sh"
TimeoutStartSec=4h
EOF

sed 's/^Unit=immunefy-audit\.service$/Unit=immunefy-audit.service/' \
  "$auditor_dir/systemd/immunefy-audit.timer" > "$timer_tmp"
mv -Tn -- "$service_tmp" "$service_unit"
if [[ -e "$service_tmp" ]]; then
  printf 'Refusing to overwrite a service unit created during installation.\n' >&2
  exit 1
fi
mv -Tn -- "$timer_tmp" "$timer_unit"
if [[ -e "$timer_tmp" ]]; then
  printf 'Refusing to overwrite a timer unit created during installation.\n' >&2
  exit 1
fi
trap - EXIT

systemctl --user daemon-reload
systemctl --user enable --now immunefy-audit.timer
printf 'Enabled workspace timer for %s\n' "$audit_home"
