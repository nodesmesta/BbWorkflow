# Installed Immunefy workspace

This directory is the workflow controller installed at `$AUDIT_HOME/.auditor` (default `$HOME/.audit/.auditor`). Protocol workspaces and reports live under `$AUDIT_HOME/protocols/<protocol>/assets/<official-asset-id>/`.

Run `scripts/setup-runtime.sh` to provision pinned Python environments, the Immunefi MCP source, Knowledge corpus, and RAG index under the audit workspace. Review `config.env`, then run `scripts/register-codex.sh` to install the Codex agents and skills and register MCP servers. Existing MCP entries with matching names are left unchanged.

The runner discovers and audits one actionable asset per invocation. It stores asset reports by source commit and Pashov/PoC artifacts in that asset's revision directory. Protocol source remains read-only; PoC and test artifacts stay in the isolated revision workspace.

Timer activation is optional. Run `scripts/enable-user-timer.sh` to enable one per-user timer that starts the next run five minutes after the previous run completes.
