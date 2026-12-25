# <Report title — finding title or audit result>

- **Asset:** <official asset id and name>
- **Unit:** <unit_id>
- **Contract / Source:** <contract_name> — `<contract_path>`
- **Repository / Revision:** <repository URL> @ `<commit>`
- **Audited at:** <timestamp>
- **Result:** `<no_findings | leads_only | findings>` — <counts by severity if findings>
- **Program rules checked at:** <date and reference>
- **Machine-readable findings:** [findings.json](findings.json)
- **Pashov artifact:** [full-report.md](<relative path to .solidity-auditor/runs/<stamp>/full-report.md>)

## Executive Summary

<One short paragraph in the style of a competition report: what was reviewed, whether any supported finding exists, and the highest impact. For no findings: state clearly that no supported vulnerability or unresolved lead was found.>

## Scope and Provenance

- Chain / address / role / implementation: <if available>
- Source origin and exact revision: <repo or verified-source snapshot>
- Explorer / source evidence: <reference to manifest/evidence>
- Mapping status: <verified/partial/unresolved>
- Knowledge queries and citations: <queries plus exact references; state retrieval misses>

## Confirmed Findings

<!-- Repeat this block for each finding in findings.json. If findings is empty, replace the block with "None." No finding may be confirmed without evidence and (when required by program rules) a PoC. -->

### [<Critical|High|Medium|Low>] F-01 — <Title>

- **Severity:** <severity> — <why this severity under the official program rubric>
- **Impact category:** <accepted impact category from the official program rules>
- **Eligibility:** eligible — <program rule reference>
- **Confidence:** <NN/100>
- **Location:** [<Contract.function>](<repository URL>/blob/<commit>/<contract_path>#L<start>-L<end>) (`<contract_path>:<start>-<end>`)
- **PoC status:** <created | not_required | not_created | failed> — <artifact path or command>

#### Summary

<One or two sentences: vulnerable pattern and why it is exploitable.>

#### Root cause

<Explain the implementation flaw and why the observed behavior violates the intended invariant.>

**Codebase location:** [<Contract.function>](<repository URL>/blob/<commit>/<contract_path>#L<start>-L<end>)

```solidity
<exact code excerpt with the vulnerable lines marked>
```

#### Attack path

**Preconditions:**
- <attacker capability, state, timing, or economic condition>

**Steps:**
1. <concrete step>
2. <concrete step>

#### Impact

<Concrete consequence for protocol/users, affected assets, and why it maps to the stated impact category and severity.>

#### Recommendation

<Specific fix, including the invariant it restores.>

```diff
- <vulnerable line>
+ <fixed line>
```

#### Proof of Concept

<Commands, test name, artifact path, and observed result. If the program does not require a PoC, say so and cite the rule. If a required PoC could not be built, do not confirm the finding: record a lead or blocker instead.>

#### Evidence

- `<contract_path>:<start>-<end>` — <what the code proves>
- <Pashov full-report reference, Knowledge citation, or source trace>

---

## Unconfirmed Leads

<!-- Repeat for each lead in findings.json; replace with "None." when empty. Do not assign a confirmed severity or claim bounty eligibility. -->

### L-01 — <Title>

- **Confidence:** <NN/100>
- **Location:** [<Contract.function>](<repository URL>/blob/<commit>/<contract_path>#L<start>-L<end>) (`<contract_path>:<start>-<end>`)
- **Summary:** <what was observed and why it is not yet confirmed>
- **Open questions:** <missing precondition, harness, deployment fact, or evidence>
- **Pashov reference:** <reference into full-report.md>

## Out-of-Scope / Known Issues

<!-- List excluded, documented, or known candidates with the exact program rule reference; replace with "None." when empty. -->

## Coverage and Limitations

- Limitations: <what was not verified>
- Unresolved assumptions: <assumptions left open>
- Pashov pass: <12/12 roles completed, stamp, link to full-report.md>
- Artifacts: findings.json, execution-notes.md, PoC files under this unit directory.
