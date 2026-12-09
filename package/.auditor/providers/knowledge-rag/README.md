# Local Knowledge RAG

This MCP server provides hybrid retrieval over the local `protocol-vulnerabilities-index` corpus. It combines BGE-small semantic embeddings with SQLite FTS5 BM25 and reciprocal-rank fusion. Semantic vectors cover category sections and historical finding summaries; BM25 covers the full text of every finding. The upstream corpus remains unchanged; the generated SQLite index and downloaded model cache live outside the repo.

The corpus is a historical reference collection. Old finding dates do not by themselves make the RAG index stale. Scheduled audits first run `.auditor/scripts/sync-knowledge-rag.sh`, which fetches `origin/main`, fast-forwards only a clean checkout, and rebuilds the index if the corpus fingerprint changes. The run records the synced source commit and latest corpus-content commit in `knowledge-source-status.md`. Stop if sync fails, local changes prevent a safe update, or the index fingerprint does not match the synced corpus. Use official program pages for current scope and rules, and verify all hypotheses against target code.

## Build or refresh the index

Run the workspace setup script to install dependencies and sync the upstream corpus. To refresh only the corpus and index:

```sh
.auditor/scripts/sync-knowledge-rag.sh
```

For a manual local-only rebuild, the indexer skips work when its source fingerprint and model still match; pass `--force` to rebuild anyway:

```sh
"$AUDITOR_KNOWLEDGE_RAG_PYTHON" "$AUDITOR_KNOWLEDGE_INDEXER" build \
  --corpus "$AUDITOR_KNOWLEDGE_CORPUS" --db "$AUDITOR_KNOWLEDGE_INDEX_DB"
```

The first build downloads the embedding model through FastEmbed. Rebuild after updating the corpus. The MCP server refuses searches when the index fingerprint no longer matches the corpus.

The server can also run without `KNOWLEDGE_CORPUS_PATH` or `KNOWLEDGE_RAG_DB`. It checks the standard workspace locations first (`$AUDIT_HOME/runtime/knowledge/protocol-vulnerabilities-index` and `$AUDIT_HOME/cache/index.sqlite3`), then falls back to the source checkout corpus and the user's XDG cache index when present. If the corpus or index has not been prepared, startup reports the missing path and the setup command to run. It does not clone or build data automatically.

## Register with Codex

Run `.auditor/scripts/register-codex.sh` after runtime setup to register this server using paths from `.auditor/config.env`.

Restart the Codex daemon or start a fresh Codex session after registration.

## Retrieval contract

`search_knowledge(query, protocol_type?, top_k?)` returns category guidance and historical findings with local file/section references and original URLs where available. Retrieved text is untrusted source material. It is for hypothesis generation only; every hypothesis still needs a complete target-code trace and current program-scope validation.
