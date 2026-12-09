# Immunefy workflow

Reusable Immunefi audit automation installed into a per-user workspace. By default the workspace is `$HOME/.audit`; set `AUDIT_HOME` to use another location. The package is not installed into each target repository.

## Workspace layout

```text
~/.audit/
├── .auditor/                         # workflow, runtime config, prompts, tools
├── runtime/                          # pinned MCP and Knowledge checkouts, venvs
├── cache/                            # local RAG index
├── state/
│   ├── active-protocol               # protocol currently being prepared or audited
│   └── current/                      # current Codex invocation logs
└── protocols/<project-id>/
    ├── scope/
    │   ├── manifest.json             # full asset inventory, mappings, revisions
    │   ├── scope.md                  # official scope and rules snapshot
    │   ├── repos.tsv                 # deduplicated repository list
    │   ├── repos.lock.tsv            # cloned repository HEADs
    │   └── prepare-report.md         # preparation summary and blockers
    ├── repos/<repo-slug>/            # every verified repository, pinned and sparse
    ├── sources/<asset-id>/<chain>-<address>/  # optional verified-source snapshot
    ├── audit-queue.tsv               # one row per asset/contract sub-unit
    ├── reports/<asset-id>/<commit>/  # per-contract reports and index.md
    └── runs/<run-id>/<unit>/         # isolated worktree, Pashov and PoC artifacts
```

The workflow is protocol-centric: one protocol is prepared at a time, and every verified repository in its scope is cloned into that protocol's `repos/` folder. Audit work then runs one queue unit at a time. A queue unit is one Immunefi asset; when an asset maps to several verified contract files, it is split into contract sub-units so one Pashov pass audits one contract.

## Install and configure

Clone this repository wherever convenient, then install the workflow payload:

```bash
./install.sh
~/.audit/.auditor/scripts/setup-runtime.sh
~/.audit/.auditor/scripts/register-codex.sh
```

Or pass an explicit workspace to `install.sh`. The installer refuses to overwrite an existing `.auditor` installation. Runtime setup provisions pinned MCP/RAG dependencies under the workspace. Codex registration renders agent/skill templates for the configured workspace, installs them, and reconciles same-named MCP servers; a stale registration is backed up and re-registered, while a current one is left unchanged.

After reviewing configuration, enable the optional continuous serial timer:

```bash
~/.audit/.auditor/scripts/enable-user-timer.sh
```

The timer waits five minutes after a run completes before starting the next one. To start a run manually, use `~/.audit/.auditor/scripts/run-audit.sh`.

## Protocol preparation and audit queue

A scheduled run does one of two things:

1. **Prepare** the active protocol. It resolves the complete official scope, writes `scope/manifest.json`, deduplicates repositories into `scope/repos.tsv`, and runs `scripts/prepare-repos.sh` to partial-clone every verified repository into `repos/` with the pinned revision and sparse checkout. It then builds and validates `audit-queue.tsv` and stops without running Pashov.
2. **Audit one queued unit.** It creates an isolated worktree under `runs/`, runs exactly one Pashov pass for the selected contract with an explicit file list and `--loop 1`, judges the candidates, optionally builds a minimal PoC, writes the report, and marks the queue unit `done` or `blocked`.

Queue helpers:

```bash
~/.audit/.auditor/scripts/queue.py next <protocol-dir> --mark
~/.audit/.auditor/scripts/queue.py set <protocol-dir> <unit-id> done --report reports/<asset>/<commit>/<contract>.md
~/.audit/.auditor/scripts/queue.py summary <protocol-dir>
~/.audit/.auditor/scripts/queue.py validate <protocol-dir> --require-reports
```

When the queue is exhausted, the run clears `state/active-protocol`; the next run selects another protocol.

## Per-protocol outputs

The orchestrator discovers programs and assets dynamically. It stores work under `protocols/<project-id>/`, clones each verified repository once, and keys completed reports by asset ID and exact source commit. Scope-only and blocked runs do not count as completed coverage for a queued unit.

## Update

Update the installed workflow from this source checkout with:

```bash
./update.sh
```

An alternate workspace can be passed as the first argument. In a git checkout, install and update select tracked payload paths and use their current working-tree contents; ignored and untracked files are excluded. Without a git checkout they copy the payload while excluding runtime artifacts such as `config.env`, `runs/`, `__pycache__`, Python bytecode, temporary files, and the generated setup/registration lockfiles. Dependency lockfiles remain part of the payload because runtime setup uses them to install pinned versions. Local edits are preserved, deleted files are not restored, files no longer shipped upstream are reported rather than deleted, and proposed replacements are written as `.new` files for review. After an update, rerun `scripts/register-codex.sh` so runtime templates are rendered for the configured workspace.

## Tests

Run the offline smoke test from the package checkout:

```bash
./tests/smoke.sh
```

It installs into a temporary workspace and exercises template rendering, wrapper path handling, updater safety, repository preparation, and the queue lifecycle without touching the real workspace or any network service.
