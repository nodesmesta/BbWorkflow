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
[[ -x "$workspace/.auditor/scripts/queue.py" ]] || fail "queue.py executable"
[[ -x "$workspace/.auditor/scripts/prepare-repos.sh" ]] || fail "prepare-repos.sh executable"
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

# 3. Wrapper honors AUDIT_HOME from config.env.
cat > "$work/fake-codex" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$@" > "$FAKE_CODEX_ARGS"
cat > "$FAKE_CODEX_PROMPT"
exit 0
EOF
cat > "$work/fake-sync" <<'EOF'
#!/usr/bin/env bash
mkdir -p "$1"
printf '# fake status\n' > "$1/knowledge-source-status.md"
EOF
chmod 755 "$work/fake-codex" "$work/fake-sync"
export FAKE_CODEX_ARGS="$work/codex-args.txt"
export FAKE_CODEX_PROMPT="$work/codex-prompt.txt"
cat > "$workspace/.auditor/config.env" <<EOF
AUDIT_HOME=$home
AUDITOR_CODEX_BIN=$work/fake-codex
AUDITOR_KNOWLEDGE_SYNC_SCRIPT=$work/fake-sync
EOF
"$workspace/.auditor/scripts/run-audit.sh" >/dev/null 2>&1 || fail "run-audit failed"
grep -qx "$home" "$FAKE_CODEX_ARGS" || fail "codex cwd does not use configured AUDIT_HOME"
grep -q "$home/protocols" "$FAKE_CODEX_PROMPT" || fail "prompt does not use configured AUDIT_HOME"
if grep -q '{{[A-Z_]*}}' "$FAKE_CODEX_PROMPT"; then fail "unrendered prompt placeholder"; fi
[[ -f "$home/state/current/exit-status.txt" ]] || fail "run state was not written under configured AUDIT_HOME"
pass "wrapper honors configured AUDIT_HOME"

# 4. Local deletion is preserved and upstream-removed files are reported.
rm "$workspace/.auditor/templates/report.md"
"$repo_root/update.sh" "$workspace" > "$work/update1.txt" || true
[[ ! -e "$workspace/.auditor/templates/report.md" ]] || fail "local deletion was restored"
grep -q "KEPT-LOCAL-DELETION templates/report.md" "$work/update1.txt" || fail "local deletion not reported"
mkdir -p "$workspace/.auditor/obsolete"
printf 'old\n' > "$workspace/.auditor/obsolete/old.md"
printf '%s\tobsolete/old.md\n' "$(sha256sum "$workspace/.auditor/obsolete/old.md" | cut -d' ' -f1)" \
  >> "$workspace/.auditor/.package-manifest.tsv"
"$repo_root/update.sh" "$workspace" > "$work/update2.txt" || true
[[ -f "$workspace/.auditor/obsolete/old.md" ]] || fail "obsolete file was deleted"
grep -q "OBSOLETE obsolete/old.md" "$work/update2.txt" || fail "obsolete file not reported"
[[ ! -e "$workspace/.auditor/runs" ]] || fail "update installed ignored runs/"
[[ ! -e "$workspace/.auditor/smoke-untracked.txt" ]] || fail "update installed untracked file"
if grep -q 'smoke-untracked\|smoke-junk\|__pycache__' "$workspace/.auditor/.package-manifest.tsv"; then
  fail "update manifest includes untracked cache artifacts"
fi
pass "updater preserves local deletions, reports obsolete files, and skips untracked payload"

# 5. Repository preparation and queue lifecycle.
fixture="$work/fixture-repo"
mkdir -p "$fixture/contracts" "$fixture/docs"
git -C "$fixture" init -q
git -C "$fixture" config user.email test@example.com
git -C "$fixture" config user.name test
printf 'contract A\n' > "$fixture/contracts/A.sol"
printf 'contract B\n' > "$fixture/contracts/B.sol"
printf 'docs\n' > "$fixture/docs/README.md"
git -C "$fixture" add .
git -C "$fixture" commit -qm initial
commit="$(git -C "$fixture" rev-parse HEAD)"

protocol="$work/protocol"
mkdir -p "$protocol/scope"
printf 'slug\turl\trevision\tsparse_paths\tstatus\n' > "$protocol/scope/repos.tsv"
printf 'fixture\t%s\t%s\tcontracts/\tverified\n' "$fixture" "$commit" >> "$protocol/scope/repos.tsv"
"$workspace/.auditor/scripts/prepare-repos.sh" "$protocol" >/dev/null
[[ -f "$protocol/repos/fixture/contracts/A.sol" ]] || fail "prepared repository missing contract"
[[ ! -e "$protocol/repos/fixture/docs/README.md" ]] || fail "sparse checkout not applied"

queue="$workspace/.auditor/scripts/queue.py"
"$queue" init "$protocol" >/dev/null
{
  printf 'unit_id\tasset_id\tasset_name\trepo_slug\tcommit\tcontract_path\tcontract_name\tpriority\tstatus\tattempts\treport_path\tblocker\tupdated_at\n'
  printf 'asset1--A\tasset1\tAsset One\tfixture\t%s\tcontracts/A.sol\tA\t1\tpending\t0\treports/asset1/%s/A.md\t\t\n' "$commit" "$commit"
  printf 'asset1--B\tasset1\tAsset One\tfixture\t%s\tcontracts/B.sol\tB\t2\tpending\t0\treports/asset1/%s/B.md\t\t\n' "$commit" "$commit"
} > "$protocol/audit-queue.tsv"
"$queue" validate "$protocol" >/dev/null
selected="$("$queue" next "$protocol" --mark | python3 -c 'import json,sys; print(json.load(sys.stdin)["unit_id"])')"
[[ "$selected" == "asset1--A" ]] || fail "queue returned wrong unit: $selected"
resumed="$("$queue" next "$protocol" | python3 -c 'import json,sys; print(json.load(sys.stdin)["unit_id"])')"
[[ "$resumed" == "asset1--A" ]] || fail "queue did not resume in-progress unit: $resumed"
mkdir -p "$protocol/reports/asset1/$commit"
printf '# report\n' > "$protocol/reports/asset1/$commit/A.md"
"$queue" set "$protocol" asset1--A done --report "reports/asset1/$commit/A.md" >/dev/null
"$queue" validate "$protocol" --require-reports >/dev/null
summary="$("$queue" summary "$protocol")"
python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert d["counts"]["done"] == 1 and d["counts"]["pending"] == 1' "$summary"

# Duplicate audit targets and report paths are rejected.
cp "$protocol/audit-queue.tsv" "$work/queue-backup.tsv"
printf 'asset1--A-dup\tasset1\tAsset One\tfixture\t%s\tcontracts/A.sol\tA\t3\tpending\t0\treports/asset1/%s/A-dup.md\t\t\n' "$commit" "$commit" >> "$protocol/audit-queue.tsv"
if "$queue" validate "$protocol" >/dev/null 2>"$work/dup.err"; then fail "duplicate audit target passed validation"; fi
grep -q 'duplicate audit target' "$work/dup.err" || fail "duplicate target not reported"
cp "$work/queue-backup.tsv" "$protocol/audit-queue.tsv"
printf 'asset1--B-dup\tasset1\tAsset One\tfixture\t%s\tcontracts/B.sol\tB\t3\tpending\t0\treports/asset1/%s/A.md\t\t\n' "$commit" "$commit" >> "$protocol/audit-queue.tsv"
if "$queue" validate "$protocol" >/dev/null 2>"$work/dup2.err"; then fail "duplicate report_path passed validation"; fi
grep -q 'duplicate report_path' "$work/dup2.err" || fail "duplicate report_path not reported"
cp "$work/queue-backup.tsv" "$protocol/audit-queue.tsv"
pass "prepare, queue selection, duplicate rejection, report gating, and validation"

# 6. npm CLI wrapper.
node_bin="$(command -v node || true)"
if [[ -n "$node_bin" ]]; then
  [[ "$("$node_bin" "$repo_root/bin/cli.js" --version)" == "$(cat "$repo_root/VERSION")" ]] \
    || fail "CLI version mismatch"
  "$node_bin" "$repo_root/bin/cli.js" --help >/dev/null || fail "CLI help failed"
  cli_ws="$work/cli-workspace"
  "$node_bin" "$repo_root/bin/cli.js" install --workspace "$cli_ws" >/dev/null || fail "CLI install failed"
  [[ -x "$cli_ws/.auditor/scripts/queue.py" ]] || fail "CLI install is missing the payload"
  [[ ! -e "$cli_ws/.auditor/runs" ]] || fail "CLI install copied runs/"
  "$node_bin" "$repo_root/bin/cli.js" doctor --workspace "$cli_ws" >/dev/null || fail "CLI doctor failed"
  pass "npm CLI installs and diagnoses"
else
  pass "npm CLI skipped (node missing)"
fi

printf '\nAll smoke tests passed.\n'
