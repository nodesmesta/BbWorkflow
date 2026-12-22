# Address-only asset resolution

Use this procedure when an Immunefi asset lists a contract address (or an address plus a name) instead of a repository path. The goal is an exact chain + address + source mapping with recorded evidence. Never guess a repository from a contract name.

## 1. Normalize the asset

- Record the official asset name, network, address, and any version or implementation note exactly as published.
- Normalize EVM addresses to lowercase `0x` plus 40 hex characters for comparison, and keep the official checksummed form for display. Handle non-EVM addresses with the chain's native format.
- Treat the same address on different chains as different assets. Never merge them.
- Record whether the address is a proxy, implementation, library, token, or unknown. Do not assume an address is the implementation just because it has code.

## 2. Resolve through the configured web/browser MCP server first

Use the configured web/browser MCP search/fetch tools (the enabled server exposing the web/browser tool contract) before any other web mechanism. Run searches that combine the exact address, chain, and contract name, for example:

```text
"0x<address>" <chain> <contract name>
"0x<address>" <project> deployment
"0x<address>" site:<official-explorer-domain>
```

Then fetch and record, in this order:

1. The official Immunefi asset page and the project's official deployment/contracts documentation.
2. The chain's official block explorer address page and verified-source page.
3. Sourcify or another independent verified-source registry when available.
4. The project's official repository, deployment JSON, or release tag.

Do not use a search snippet, a third-party bounty aggregator, or a lookalike explorer as final evidence. Use the official explorer domain for the chain and verify the page address matches the asset exactly.

Explorer HTML pages can be large and slow, and a fetch may be truncated. When the returned content includes a continuation (`snapshot_id` plus `start`), continue fetching until the contract name, proxy/implementation fields, and verified-source status are present. Prefer structured endpoints for cross-checking once the official explorer domain is confirmed, for example the chain explorer's address API and the Sourcify v2 contract endpoint; record which endpoint supplied each fact. Never treat a truncated page as evidence that a field is absent.

## 3. Resolve proxies to their implementation

For a proxy asset, find the implementation address from the explorer's "Read as Proxy" / "Implementation" field, an EIP-1967 implementation slot, or the project's documented upgrade mechanism. Record both the proxy and implementation addresses and explain which one is in scope.

- If the program scope covers the deployed proxy behavior, audit the implementation source together with the proxy's upgrade/authorization surface.
- If only the implementation is in scope, queue the implementation source and record that decision.
- If the implementation is unverified or the proxy is not upgradeable, record the resulting limitation instead of inventing a mapping.

## 4. Map to exact source

Accept a mapping only when the evidence identifies all of the following:

- the same chain and exact address;
- the contract name/role at that address;
- the repository and path, or a complete verified-source snapshot;
- the exact revision, tag, or immutable source hash.

Use the explorer's verified-source metadata, Sourcify metadata, repository deployment records, and release tags to cross-check. A repository default branch, an organization URL, a contract-name match, or a "similar match" explorer result is not sufficient.

If an exact public repository revision cannot be established but the explorer shows complete verified source for the exact address, create an immutable snapshot instead of dropping the asset:

```text
protocols/<project-id>/sources/<asset-id>/<chain>-<address>/
├── SOURCE.json      # chain, address, proxy/implementation, explorer URL, compiler, retrieval time, file hashes
└── ...              # fetched verified source files
```

Initialize a git repository in that snapshot, commit it, and register it in `scope/repos.tsv` as a normal `verified` row using the protocol-relative snapshot path (`sources/<asset-id>/<chain>-<address>`) as `url` and the commit as `revision`. Record `source_origin: verified-explorer-snapshot` in the manifest and queue the snapshot's contract file. Do not execute build scripts from fetched source.

When several scope assets share one address, confirm each against the deployed compilation target before queueing. The same address cannot be both `StakedUSDe.sol` and `StakedUSDeV2.sol`; mark any row whose declared contract does not match the verified compilation target as `partial` and queue only the matching row.

If the explorer source is incomplete, unverified, or does not match the address, record `partial` or `unresolved` and do not queue it.

## 5. Record evidence in the manifest

For every address-only asset, `scope/manifest.json` must include at least:

```json
{
  "asset_id": "...",
  "asset_name": "...",
  "chain": "...",
  "address": "0x...",
  "address_role": "proxy|implementation|direct|unknown",
  "implementation_address": "0x... or null",
  "verified_contract_name": "contract name from verified-source metadata",
  "explorer_url": "https://...",
  "source_origin": "repository|verified-explorer-snapshot|official-docs",
  "repository_url": "... or null",
  "revision": "... or null",
  "source_paths": ["..."],
  "mapping_status": "verified|partial|unresolved",
  "evidence": [
    {
      "kind": "official-scope|official-docs|explorer|sourcify|repository",
      "url": "https://...",
      "retrieved_at": "YYYY-MM-DDTHH:MM:SSZ",
      "matched": "exact address|implementation slot|deployment record|source hash",
      "notes": "..."
    }
  ],
  "blockers": []
}
```

Add the same chain/address/implementation details to `scope/scope.md`. The prepare report must list address-only assets, whether each resolved, and every unresolved reason.

## 6. Stop conditions

- Address or chain cannot be confirmed from an official source: `unresolved`.
- Address is confirmed but source/revision cannot be tied to it: `partial`.
- Explorer shows a proxy but the implementation is unknown or unverified: `partial`.
- Only a contract name or "similar match" is available: `unresolved`.
- Evidence conflicts across official sources: stop and record the conflict; do not pick the more convenient source.
- Never queue an address-only asset merely because it has the same name as an in-scope repository contract.
