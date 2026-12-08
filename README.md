# Immunefy workflow

Reusable Immunefi audit automation installed into a per-user workspace. By default the workspace is `$HOME/.audit`; set `AUDIT_HOME` to use another location. The package is not installed into each target repository.

## Workspace layout

```text
~/.audit/
├── .auditor/                         # workflow, runtime config, prompts, tools
├── runtime/                          # pinned MCP and Knowledge checkouts, venvs
├── cache/                            # local RAG index
├── state/                            # lock and current Codex invocation logs
└── protocols/<protocol>/assets/<id>/ # persistent per-asset workspaces
    ├── source/                       # verified source checkout
    ├── reports/<commit>.md           # completed reports keyed by source revision
    └── revisions/<commit>/           # scope, task, Pashov and PoC artifacts
```

Protocol and asset directories are stable; source revisions key the report and run artifacts. Timestamps are metadata inside reports, not workspace directory names.

## Install and configure

Clone this repository wherever convenient, then install the workflow payload:

```bash
./install.sh
~/.audit/.auditor/scripts/setup-runtime.sh
~/.audit/.auditor/scripts/register-codex.sh
```

Or pass an explicit workspace to `install.sh`. The installer refuses to overwrite an existing `.auditor` installation. Runtime setup provisions pinned MCP/RAG dependencies under the workspace. Codex registration installs the skills and agents and registers the MCP servers; it leaves existing same-named MCP entries unchanged.

After reviewing configuration, enable the optional continuous serial timer:

```bash
~/.audit/.auditor/scripts/enable-user-timer.sh
```

The timer waits five minutes after a run completes before starting the next one. To start a run manually, use `~/.audit/.auditor/scripts/run-audit.sh`.

## Per-asset outputs

The orchestrator discovers programs and assets dynamically. It stores work under `protocols/<protocol-slug>/assets/<official-asset-id>/`, reuses a source checkout only after checking its origin, and keys completed reports and run artifacts by the exact source commit. Scope-only and blocked runs do not count as completed coverage.

## Update

Update the installed workflow from this source checkout with:

```bash
./update.sh
```

An alternate workspace can be passed as the first argument. Local edits are preserved and proposed replacements are written as `.new` files for review.
