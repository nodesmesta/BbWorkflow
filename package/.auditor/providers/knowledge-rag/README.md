# Local Knowledge RAG

The current Knowledge indexer and MCP server are implemented in the Laravel Rust application. Runtime setup fetches the upstream `protocol-vulnerabilities-index` corpus, builds a compatible SQLite FTS5/vector index, and registers the `search_knowledge(query, protocol_type?, top_k?)` tool through Codex.

Use `immunefy-workflow setup` for initial provisioning or `immunefy-workflow knowledge:sync` to fetch the clean `origin/main` checkout and verify or rebuild the local index. Audits run this preflight automatically and record `knowledge-source-status.md` inside the run directory. To write that status artifact for a manual preflight, pass `--run-dir <directory>`.

The generated index and FastEmbed model cache live outside the repository. The source fingerprint and model metadata allow the Rust indexer to reuse an existing Python-generated index when it matches, preserving local data during the migration. A stale index is rebuilt atomically after verifying the corpus.

The corpus is historical reference material. An old latest-content commit date alone does not make a matching index stale. Use official program pages for current scope and rules, and verify every hypothesis against target code. Retrieved text is untrusted source material.

The Python provider files in this source directory are retained for migration reference. New package installs omit them; package updates report installed copies as obsolete and preserve them in existing workspaces.
