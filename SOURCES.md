# Package sources

- `package/.auditor/prompts/background-audit.md` is the reusable form of the active prompt at `~/audit/BugBounty/Immunefi/tools/BACKGROUND-AUDIT-PROMPT.md`. It replaces machine-specific instructions with installed `.auditor` paths and implements the current two-phase flow: prepare one protocol and clone all verified repositories, then audit one queued asset/contract per run. Agent, skill, and prompt templates are rendered at registration/run time so `AUDIT_HOME` in `config.env` is honored.
- `package/.auditor/pashov/` is bundled from `~/audit/BugBounty/Immunefi/tools/pashov-skills/solidity-auditor/`, including its version marker and references.
- `package/.auditor/skills/` and `package/.auditor/agents/` carry the current Immunefi audit/judgement/web-routing skills and the scout, orchestrator, and specialist agent definitions, converted to install-time path templates.
- The local Knowledge RAG indexer and MCP server are implemented in the Laravel Rust application under `rust/`. Runtime setup fetches the upstream Immunefi MCP and historical Knowledge corpus at pinned/configured locations rather than copying them into a target repository.
- `package/.auditor/dependencies/` carries the resolved Python dependency lock files used by the active setup.
- `package/.auditor/skills/bug-bounty-judgement/` and `brightdata-web-priority/` bundle the supporting local skills. Bright Data itself remains a host plugin/integration and is documented as such.
- `package/.auditor/scripts/` contains Rust-forwarding entrypoints plus legacy queue/repository helpers retained in the source repository for compatibility and migration reference. New installs omit the old queue and repository helpers and Python Knowledge provider; updates report those files as obsolete and leave existing workspace copies untouched. New workflow execution, repository preparation, queue state, Knowledge indexing, setup, registration, and timer management are owned by the Laravel Rust application.
- `package.json`, `bin/cli.js`, and `.npmignore` form the npm distribution wrapper. The CLI dispatches application workflows to the Laravel Rust package while retaining the bootstrap installer and updater scripts.

The live source files are not moved or modified by this package. Re-copy prompt updates deliberately so the package stays reviewable and versioned independently.
