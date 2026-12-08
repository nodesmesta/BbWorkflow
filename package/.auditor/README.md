# Installed Immunefy auditor

This directory contains the installed prompt, runner, report templates, and optional systemd timer template. It does not modify project source code.

Package updates are managed from the source tree with `update.sh`. The updater preserves run output, local configuration, and edited files; conflicting incoming files are saved with a `.new` suffix for review.

## Provision and register

Run `scripts/setup-runtime.sh` to provision the separate Python environments, fetch the pinned Immunefi MCP server, clone the Knowledge corpus, and build the RAG index. It creates `config.env` with local paths while leaving an existing configuration untouched.

Run `scripts/register-codex.sh` to register the Immunefi and Knowledge RAG MCP servers and install the workflow skills and three custom agents under the configured Codex home. Existing, different agent/skill/server entries are left untouched by default. After reviewing a package update, `scripts/register-codex.sh --refresh` backs up conflicting global agent/skill files before replacing them. Existing MCP server entries are never automatically replaced. Start a fresh Codex session after registration.

Host-level requirements and integrations that cannot be bundled into `.auditor` are listed in `dependencies/integrations.md`.

`AUDITOR_CODEX_BIN` defaults to `codex`. `AUDITOR_RUNS_DIR` defaults to `.auditor/runs` under the target repository. The runner stops before Codex if Knowledge synchronization or index-fingerprint validation fails.

## Run

```bash
.auditor/scripts/run-audit.sh /path/to/target-repository
```

Each run gets a timestamped directory. The prompt allows one in-scope asset slice, requires official scope/source mapping and contract-specific Knowledge retrieval, and authorizes a minimal local PoC plus relevant tests only after a candidate has a complete code trace, plausible attacker preconditions, and a potentially eligible impact. Production source remains read-only. Never broadcast transactions or contact a project from this workflow.

Installing this package does not enable a timer. After runtime setup, opt in to continuous serial scheduling with a five-minute cooldown using `scripts/enable-user-timer.sh /path/to/target-repository`; this creates repository-specific systemd user units and refuses to overwrite existing ones.
