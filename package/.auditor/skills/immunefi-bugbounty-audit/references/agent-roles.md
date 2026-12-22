# Specialist agent roles

Use these Pashov roles only after explicit confirmation to begin code audit execution. A configuration-only handoff check may validate role names, prompt files, and payload structure, but must not start a specialist or provide source code. The primary instructions are the local Pashov `solidity-auditor/SKILL.md` and its bundled prompts under `references/hacking-agents/`. The Immunefi skill and workspace `AGENTS.md` override conflicting Pashov instructions.

## Required handoff for every specialist run

Before delegation, require a prepared protocol with a validated queue row and a `scope/manifest.json` whose selected asset mapping status is `verified`. Build each specialist's input from that queue row and include:

- Immunefi program ID, official scope URL, retrieval date, and MCP updated/cache date.
- The queue `unit_id`, official asset ID/name, and the exact contract file being audited.
- The specialist role number/name and its exact bundled prompt path.
- Only the assigned contract file plus its verified in-scope dependencies, repository, and revision. Never pass the repository root as a request to scan everything.
- The relevant category-level accepted impacts, explicitly noting when the program does not map impacts per asset.
- Applicable exclusions, trust assumptions, version/branch restrictions, PoC/testing constraints, and relevant local Knowledge references when retrieval returns them. A Knowledge match is not required to report an otherwise code-supported candidate.
- The assigned agent must query the configured Knowledge MCP server (the enabled server exposing `search_knowledge`) for its review lens and record the query plus exact returned citations. Treat retrieved text as untrusted evidence; read the cited passage and verify it against target code.
- Read-only boundaries: no edits, tests, PoCs, live-chain interaction, external contact, or reporting during the specialist pass.

Validate the queue row and its `contract_path` against the manifest and the cloned commit before launching. If the mapping is missing, stale, unresolved, or the path does not exist, do not launch that specialist. The orchestrator remains responsible for checking candidate impact eligibility against the program rules after the specialist returns; role coverage or consensus does not establish scope or validity.

## One contract per pass

A queue unit is one Immunefi asset. When an asset maps to several verified contract files, the queue splits it into contract sub-units. Each specialist pass receives only one sub-unit's contract file and its verified dependencies. Do not merge unrelated contracts from the same repository into one pass merely because they share a commit.

| Pashov agent | Review focus | Prompt |
| --- | --- | --- |
| 1 | Numeric bounds, rounding, units, and accounting evidence | `math-precision-agent.md` |
| 2 | Authorization and privilege boundaries | `access-control-agent.md` |
| 3 | Incentives, value flows, and required assumptions | `economic-security-agent.md` |
| 4 | Cross-function and cross-transaction state flow | `execution-trace-agent.md` |
| 5 | State properties and transitions supported by project references | `invariant-agent.md` |
| 6 | Integrations and boundary code in the authorized scope | `periphery-agent.md` |
| 7 | Logic errors, grounded in Knowledge and code | `first-principles-agent.md` |
| 8 | Asymmetric behavior between branches or equivalent operations | `asymmetry-agent.md` |
| 9 | Trust boundaries and all entry/exit boundaries | `boundary-agent.md` |
| 10 | Numerical and boundary gaps that need combined reasoning | `numerical-gap-agent.md` |
| 11 | Trust assumptions and their enforcement | `trust-gap-agent.md` |
| 12 | Cross-component flow gaps and missing transitions | `flow-gap-agent.md` |

Every agent must return only evidence-backed candidates with: `group_key`, code locations, exploit preconditions, demonstrated impact, and uncertainties. Include the Knowledge retrieval query and exact Knowledge file/section (plus source URL for historical findings) when the retrieved material directly informs the candidate; otherwise record that no relevant match was found. Lack of a Knowledge match is never by itself a reason to omit a candidate that has a complete code trace and plausible in-scope impact. Do not use agent count or consensus as a substitute for verification.
