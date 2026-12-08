# Package sources

- `package/.auditor/prompts/background-audit.md` is the reusable form of the active prompt at `~/audit/BugBounty/Immunefi/tools/BACKGROUND-AUDIT-PROMPT.md`. It replaces machine-specific instructions with installed `.auditor` paths and keeps the current one-slice scope, contract-aware Knowledge retrieval, local PoC/test authorization, and no-live-transaction boundary.
- `package/.auditor/pashov/` is bundled from `~/audit/BugBounty/Immunefi/tools/pashov-skills/solidity-auditor/`, including its version marker and references.
- `package/.auditor/skills/` and `package/.auditor/agents/` carry the current Immunefi audit/judgement/web-routing skills and the scout, orchestrator, and specialist agent definitions, converted to install-time path templates.
- `package/.auditor/providers/knowledge-rag/` contains the local RAG server/indexer and its pinned dependency lock. Immunefi MCP server code and the historical corpus are installed by the runtime setup script at pinned/configured locations rather than copied into a target repository.
- `package/.auditor/dependencies/` carries the resolved Python dependency lock files used by the active setup.
- `package/.auditor/skills/bug-bounty-judgement/` and `brightdata-web-priority/` bundle the supporting local skills. Bright Data itself remains a host plugin/integration and is documented as such.
- `package/.auditor/scripts/` and the installer are the reusable runner and installation logic for this package.

The live source files are not moved or modified by this package. Re-copy prompt updates deliberately so the package stays reviewable and versioned independently.
