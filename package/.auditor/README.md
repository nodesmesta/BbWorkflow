# Installed Immunefy workspace

This directory is the workflow controller installed at `$AUDIT_HOME/.auditor` (default `$HOME/.audit/.auditor`). Protocol workspaces live under `$AUDIT_HOME/protocols/<project-id>/`.

Run `scripts/setup-runtime.sh` to provision pinned Python environments, the Immunefi MCP source, Knowledge corpus, and RAG index under the audit workspace. Review `config.env`, then run `scripts/register-codex.sh` to render and install the Codex agents and skills and to register or reconcile MCP servers against the configured runtime. A stale same-named MCP entry is backed up and re-registered; a current one is left unchanged.

A protocol is prepared before it is audited. Preparation writes `scope/manifest.json`, clones every verified repository into `repos/` with `scripts/prepare-repos.sh`, and builds `audit-queue.tsv`. Address-only assets are resolved with Bright Data and the official explorer; when no exact repository revision exists but complete verified source does, prepare an immutable snapshot under `sources/<asset-id>/<chain>-<address>/`. Auditing then takes one queue unit per run, creates an isolated worktree under `runs/`, runs one Pashov pass for the selected contract, and writes `reports/<asset-id>/<commit>/`. Locally provided reports and queue state are never overwritten.

Timer activation is optional. Run `scripts/enable-user-timer.sh` to enable one per-user timer that starts the next run five minutes after the previous run completes.
