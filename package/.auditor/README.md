# Installed Immunefy workspace

This directory is the workflow controller installed at `$AUDIT_HOME/.auditor` (default `$HOME/.audit/.auditor`). Protocol workspaces live under `$AUDIT_HOME/protocols/<project-id>/`.

Run `immunefy-workflow setup` to provision the pinned runtime and Immunefi MCP source, synchronize the Knowledge corpus, and build its local Rust RAG index under the audit workspace. Review `config.env`, then run `immunefy-workflow register` to render and install the Codex agents and skills and reconcile MCP servers against the configured runtime. A stale same-named MCP entry is backed up and re-registered; a current one is left unchanged.

A protocol is prepared before it is audited. The Laravel Rust controller stores durable protocol and queue state in SQLite. Scope resolution writes staged manifest/repository/queue files; the Rust workflow validates them, clones verified repositories, imports units, and creates an isolated worktree for each audit. Address-only assets are resolved with Bright Data and the official explorer; when no exact repository revision exists but complete verified source does, prepare an immutable snapshot under `sources/<asset-id>/<chain>-<address>/`. Each audit is limited to one contract and one Pashov pass. Rust validates and publishes reports under `reports/<asset-id>/<commit>/`. Existing reports and user data are preserved.

Timer activation is optional. Run `immunefy-workflow timer` to enable one per-user timer that starts the next Rust workflow five minutes after the previous run completes.
