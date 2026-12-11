#!/usr/bin/env bash
# Offline smoke test for the workflow package. Does not touch the real workspace,
# Codex configuration, or network services.
set -euo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
tmp_base="${TMPDIR:-/tmp}"
[[ -d "$tmp_base" ]] || tmp_base=/tmp
work="$(mktemp -d "$tmp_base/immunefy-smoke.XXXXXX")"
junk_run="$repo_root/package/.auditor/runs/smoke-junk.txt"
junk_untracked="$repo_root/package/.auditor/smoke-untracked.txt"
cleanup() {
  rm -f -- "$junk_run" "$junk_untracked"
  rmdir -- "$repo_root/package/.auditor/runs" 2>/dev/null || true
  rm -rf -- "$work"
}
trap cleanup EXIT
mkdir -p -- "$(dirname -- "$junk_run")"
printf 'junk\n' > "$junk_run"
printf 'untracked\n' > "$junk_untracked"

pass() { printf 'PASS %s\n' "$1"; }
fail() { printf 'FAIL %s\n' "$1" >&2; exit 1; }

# 1. Syntax checks.
for script in "$repo_root/install.sh" "$repo_root/update.sh" "$repo_root"/package/.auditor/scripts/*.sh; do
  bash -n "$script" || fail "bash syntax: $script"
done
PYTHONPYCACHEPREFIX="$work/pycache" python3 -m py_compile \
  "$repo_root/package-manager.py" \
  "$repo_root/package/.auditor/scripts/queue.py" \
  "$repo_root/package/.auditor/providers/knowledge-rag/server.py" \
  "$repo_root/package/.auditor/providers/knowledge-rag/indexer.py"
pass "scripts compile"

# 2. Install into an isolated workspace.
workspace="$work/workspace"
home="$work/audit-home"
codex_home="$work/codex-home"
mkdir -p "$home" "$codex_home"
"$repo_root/install.sh" "$workspace" >/dev/null
[[ -x "$workspace/.auditor/scripts/run-audit.sh" ]] || fail "run-audit.sh executable"
[[ -x "$workspace/.auditor/scripts/register-codex.sh" ]] || fail "register-codex.sh executable"
[[ -f "$workspace/.auditor/manifest.toml" ]] || fail "installed workflow manifest missing"
[[ -f "$workspace/.auditor/skills/immunefi-bugbounty-audit/references/address-resolution.md" ]] || fail "address-resolution reference missing"
grep -q '{{AUDIT_HOME}}' "$workspace/.auditor/prompts/background-audit.md" || fail "prompt is not a runtime template"
grep -q '{{AUDIT_HOME}}' "$workspace/.auditor/agents/immunefi-orchestrator.toml" || fail "agent is not a runtime template"
pass "install leaves runtime templates unrendered"
[[ ! -e "$workspace/.auditor/runs" ]] || fail "install copied ignored runs/"
[[ ! -e "$workspace/.auditor/smoke-untracked.txt" ]] || fail "install copied untracked file"
if find "$workspace/.auditor" \( -name '__pycache__' -o -name '*.pyc' \) -print -quit | grep -q .; then
  fail "install copied Python cache"
fi
if grep -q 'smoke-untracked\|smoke-junk\|__pycache__' "$workspace/.auditor/.package-manifest.tsv"; then
  fail "install manifest includes untracked cache artifacts"
fi
pass "install ships tracked payload only"

# 3. Compatibility wrapper dispatches through the Rust npm CLI and honors AUDIT_HOME.
cat > "$work/fake-workflow-cli" <<'EOF'
#!/usr/bin/env node
'use strict';
require('node:fs').writeFileSync(process.env.FAKE_CODEX_ARGS, `${process.argv.slice(2).join('\n')}\n`);
EOF
chmod 755 "$work/fake-workflow-cli"
export FAKE_CODEX_ARGS="$work/codex-args.txt"
cat > "$workspace/.auditor/config.env" <<EOF
AUDIT_HOME=$home
AUDITOR_WORKFLOW_CLI=$work/fake-workflow-cli
EOF
"$workspace/.auditor/scripts/run-audit.sh" run >/dev/null 2>&1 || fail "run-audit dispatcher failed"
grep -qx 'run' "$FAKE_CODEX_ARGS" || fail "dispatcher did not select the Rust run command"
grep -qx -- '--workspace' "$FAKE_CODEX_ARGS" || fail "dispatcher omitted --workspace"
grep -qx "$home" "$FAKE_CODEX_ARGS" || fail "dispatcher does not use configured AUDIT_HOME"
pass "compatibility wrapper dispatches to the Rust CLI with configured AUDIT_HOME"

# 4. Local deletion is preserved and upstream-removed files are reported.
rm "$workspace/.auditor/templates/report.md"
"$repo_root/update.sh" "$workspace" > "$work/update1.txt" 2>&1 || true
[[ ! -e "$workspace/.auditor/templates/report.md" ]] || fail "local deletion was restored"
grep -q "KEPT-LOCAL-DELETION templates/report.md" "$work/update1.txt" || fail "local deletion not reported"
mkdir -p "$workspace/.auditor/obsolete"
printf 'old\n' > "$workspace/.auditor/obsolete/old.md"
printf '%s\tobsolete/old.md\n' "$(sha256sum "$workspace/.auditor/obsolete/old.md" | cut -d' ' -f1)" \
  >> "$workspace/.auditor/.package-manifest.tsv"
"$repo_root/update.sh" "$workspace" > "$work/update2.txt" 2>&1 || true
[[ -f "$workspace/.auditor/obsolete/old.md" ]] || fail "obsolete file was deleted"
grep -q "OBSOLETE obsolete/old.md" "$work/update2.txt" || fail "obsolete file not reported"
[[ ! -e "$workspace/.auditor/runs" ]] || fail "update installed ignored runs/"
[[ ! -e "$workspace/.auditor/smoke-untracked.txt" ]] || fail "update installed untracked file"
if grep -q 'smoke-untracked\|smoke-junk\|__pycache__' "$workspace/.auditor/.package-manifest.tsv"; then
  fail "update manifest includes untracked cache artifacts"
fi
pass "updater preserves local deletions, reports obsolete files, and skips untracked payload"

# 5. The retired shell/Python queue is not shipped; the Rust CLI owns workflow state.
[[ ! -e "$workspace/.auditor/scripts/queue.py" ]] || fail "retired queue.py was installed"
[[ ! -e "$workspace/.auditor/scripts/prepare-repos.sh" ]] || fail "retired prepare-repos.sh was installed"
pass "install ships the Rust-controlled workflow payload"

# 6. npm CLI wrapper.
node_bin="$(command -v node || true)"
if [[ -n "$node_bin" ]]; then
  [[ "$("$node_bin" "$repo_root/bin/cli.js" --version)" == "$(cat "$repo_root/VERSION")" ]] \
    || fail "CLI version mismatch"
  "$node_bin" "$repo_root/bin/cli.js" --help >/dev/null || fail "CLI help failed"
  cli_ws="$work/cli-workspace"
  "$node_bin" "$repo_root/bin/cli.js" install --workspace "$cli_ws" >/dev/null || fail "CLI install failed"
  [[ -f "$cli_ws/.auditor/manifest.toml" ]] || fail "CLI install is missing the payload"
  [[ ! -e "$cli_ws/.auditor/runs" ]] || fail "CLI install copied runs/"
  "$node_bin" "$repo_root/bin/cli.js" migrate --workspace "$cli_ws" >/dev/null \
    || fail "CLI migration failed"
  "$node_bin" "$repo_root/bin/cli.js" workflow:list --workspace "$cli_ws" >/dev/null \
    || fail "bundled Rust workflow:list failed"
  "$node_bin" "$repo_root/bin/cli.js" doctor --workspace "$cli_ws" >/dev/null || fail "CLI doctor failed"
  pass "npm CLI installs, migrates, runs the bundled Rust workflow, and diagnoses"
else
  pass "npm CLI skipped (node missing)"
fi

printf '\nAll smoke tests passed.\n'
