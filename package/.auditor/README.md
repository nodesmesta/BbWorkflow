# Installed Immunefy workspace

This directory is the workflow controller installed at `$AUDIT_HOME/.auditor` (default `$HOME/.audit/.auditor`). Protocol workspaces live under `$AUDIT_HOME/protocols/<project-id>/`.

The global `npm install -g bbworkflow` command installs the payload, provisions the pinned runtime and Immunefi MCP source, synchronizes the Knowledge corpus, builds its local Rust RAG index, migrates the database, and registers Codex agents, skills, and MCP servers. Review `config.env` after installation.

Runtime setup reuses existing Python virtual environments when their interpreter runs. If a managed environment is incomplete or its interpreter is broken, setup recreates it and restores dependencies from the lockfile. Symlink or non-directory paths are preserved and reported instead of being cleared.

A protocol is prepared before it is audited. The Laravel Rust controller stores durable protocol and queue state in SQLite. Scope resolution writes staged manifest/repository/queue files; the Rust workflow validates them, clones verified repositories, imports units, and creates an isolated worktree for each audit. Address-only assets are resolved with Bright Data and the official explorer; when no exact repository revision exists but complete verified source does, prepare an immutable snapshot under `sources/<asset-id>/<chain>-<address>/`. Each audit is limited to one contract and one Pashov pass. Rust validates and publishes reports under `reports/<asset-id>/<commit>/`. Existing reports and user data are preserved.

Run `bbWorkflow start` to enable the per-user timer, which starts the next Rust workflow five minutes after the previous run completes. Run `bbWorkflow stop` to stop future scheduling; an active audit finishes before the workflow remains idle.
