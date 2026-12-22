---
name: bug-bounty-judgement
description: Assess the severity, impact, or report eligibility of an existing bug bounty finding under the applicable Immunefi, Cantina, or Sherlock program rules. Use for judging a finding, not for discovering vulnerabilities or auditing code.
---

# Bug Bounty Finding Judgement

Use this skill only when the user asks to assess an existing finding's severity, impact, or eligibility for a bug bounty report. It routes judgement to the applicable program rules; it does not authorize codebase auditing, vulnerability discovery, PoC development, or report submission.

## Establish the governing rules

- Identify the platform and exact program or contest from the active conversation, supplied URL, user instructions, or relevant workspace scope/rules files. Do not infer a specific program solely from a repository or folder name when the program remains ambiguous.
- Read the program's current official scope and rules, including accepted impacts, excluded assets or behaviors, and its severity rubric. Use official platform and program sources. Do not transfer a rubric between Immunefi, Cantina, and Sherlock, or assume every program on one platform uses identical rules.
- Also consult the protocol's authoritative documentation relevant to the claimed behavior: specifications, operational guidance, developer docs, release notes, published audits, and known-issue records. Use official protocol sources and the repository version relevant to the finding when available. Treat these as primary evidence for intended behavior, trust assumptions, declared limitations, mitigations, and previously documented issues. Program rules remain the authority for bounty eligibility.
- Compare the documented behavior with the finding's exact preconditions, state transitions, actor, timing, and impact. Distinguish an exact documented scenario from a general warning that only sounds similar. Documentation does not prove the implementation is correct or erase contrary technical evidence; report material conflicts and assess implementation impact separately.
- Check when relevant documentation or audit disclosures appeared relative to the finding and any actual submission. A local report's file date does not establish when it was submitted. If the program excludes documented or previously known issues, apply that rule to the evidence and timeline; state when the relevant submission date or historical documentation is unavailable.
- If using a local rules or scope snapshot, state its saved date and do not present it as current without checking the official source when available. For public web research, follow the configured web/browser MCP workflow (skill `brightdata-web-priority`; the skill name is a legacy identifier, not a required server name).
- If the governing program or rules cannot be identified, ask for the program name or an official source before giving a final judgement.

## Assess and report

- Apply the program's rubric to the supplied finding and evidence. Explain the relevant rule and how the demonstrated impact meets or fails it; do not assign a platform severity based only on generic intuition when a program rubric exists.
- Report technical severity separately from scope and eligibility. An out-of-scope or excluded finding may still have a technical impact; do not conflate those conclusions.
- Identify evidence gaps and unknown assumptions. Give a provisional assessment only when the available evidence supports one, and label it provisional; do not overstate certainty.
- Do not start an audit, search for additional vulnerabilities, construct a PoC, or contact or submit anything to the platform or project unless the user separately requests the relevant work.
