# Immunefy workflow

Reusable Immunefi audit automation installed into a per-user workspace. By default the workspace is `$HOME/.audit`; set `AUDIT_HOME` to use another location. The package is not installed into each target repository.

## Workspace layout

```text
~/.audit/
├── .auditor/                         # workflow, runtime config, prompts, tools
├── runtime/                          # pinned MCP and Knowledge checkouts, venvs
├── cache/                            # local RAG index
├── state/
│   ├── active-protocol               # protocol currently being prepared or audited
│   └── current/                      # current Codex invocation logs
└── protocols/<project-id>/
    ├── scope/
    │   ├── manifest.json             # full asset inventory, mappings, revisions
    │   ├── scope.md                  # official scope and rules snapshot
    │   ├── repos.tsv                 # deduplicated repository list
    │   ├── repos.lock.tsv            # cloned repository HEADs
    │   └── prepare-report.md         # preparation summary and blockers
    ├── repos/<repo-slug>/            # every verified repository, pinned and full checkout
    ├── sources/<asset-id>/<chain>-<address>-<commit-prefix>/  # immutable verified-source snapshot
    ├── audit-queue.tsv               # one row per asset/contract sub-unit
    ├── reports/<asset-id>/<commit>/<repo-slug>/<contract-path>.md  # collision-safe contract reports
    └── runs/<run-id>/<unit>/         # isolated worktree, Pashov and PoC artifacts
```

The workflow is protocol-centric: one protocol is prepared at a time, and every verified repository in its scope is cloned into that protocol's `repos/` folder. Audit work then runs one queue unit at a time. A unit is one verified contract path for an Immunefi asset at a pinned commit. If an asset maps to several contract files, it produces several units so each Pashov pass covers one contract.

## License

This project is released under the MIT License; see [`LICENSE`](LICENSE). Bundled components retain their own copyright and license notices, including the Laravel Rust skeleton in [`rust/LICENSE.md`](rust/LICENSE.md) and Pashov materials in [`package/.auditor/pashov/LICENSE`](package/.auditor/pashov/LICENSE).

## Laravel Rust refactor

The Laravel Rust application is under [`rust/`](rust/README.md). It has a SQLite-backed domain schema, idempotent import commands, durable protocol discovery and scope/repository preparation workflows, a one-unit audit workflow, a dashboard for recent unit status, and a local Rust Knowledge indexer/MCP server. The CLI stores its database at `state/immunefy.sqlite` in the selected workspace. `run` migrates pending schema changes, recovers durable workflow jobs, advances one phase, and drains the Rust workflow queues; the systemd timer calls the same command. Payload installation, updates, runtime provisioning, Codex registration, and timer setup now run through Rust commands. Runtime setup retains Python for the pinned upstream Immunefi MCP and the existing audit-tool ecosystem. Bootstrap applies migrations and detects legacy protocol data; run `immunefy-workflow import-legacy` once before auditing that data.

## Install via npm

The npm package includes a prebuilt Rust executable with the ONNX Runtime linked in for Linux x64. It requires an AVX2-capable CPU and Ubuntu 24.04 or a compatible system with glibc 2.38 and libstdc++ 3.4.31 or newer:

```bash
npm cache verify && npm install -g bbworkflow
```

Verify the local npm cache before installation. `npm cache verify` checks its contents and removes invalid or orphaned entries; a full `npm cache clean` is not needed. npm fetches package metadata before it can run package scripts, so this check must happen before the install command.

The global npm install uses the bundled executable, then bootstraps the default workspace at `~/.audit`: it installs the payload, provisions the runtime, migrates the database, and registers Codex agents, skills, and MCP servers. Knowledge indexing chooses its ONNX thread count and embedding batch size from available CPU and memory, including Linux cgroup limits. When available memory is below the configured minimum, indexing is deferred and the rest of setup completes; run `bbWorkflow knowledge:sync` after resources are available. Set `AUDITOR_KNOWLEDGE_THREADS` and `AUDITOR_KNOWLEDGE_BATCH_SIZE` to `auto` for hardware-based values or to smaller numbers to cap them. `AUDITOR_KNOWLEDGE_MIN_MEMORY_GIB`, `AUDITOR_KNOWLEDGE_MEMORY_PER_THREAD_GIB`, `AUDITOR_KNOWLEDGE_MEMORY_PER_BATCH_MIB`, and the minimum/maximum batch-size settings tune the profile in `.auditor/config.env`. Source URLs, the Immunefi MCP commit pin, and Knowledge branch are also kept in this config so an operator can update them deliberately. The commit remains a full immutable SHA by default. Linux x64 installation does not need Cargo/Rust. Bootstrap still requires Python 3.11, `uv`, Git, Codex, and systemd user services. Other platforms need a compatible Cargo/Rust toolchain and build dependencies. Set `AUDIT_HOME` before installation to use another workspace. Once installation finishes, control the recurring workflow with:

When packing a release, `npm pack` builds and bundles the Linux x64 executable using Docker and an Ubuntu 24.04 build environment.

```bash
bbWorkflow start
bbWorkflow stop
```

`start` enables the serial systemd user timer; it also upgrades the exact timer service generated by older package versions. `stop` disables future runs and lets an active audit finish. The timer runs the next phase five minutes after startup or the previous run completes. Use `bbWorkflow doctor` to inspect prerequisites and installation state. `bbWorkflow run` remains available to advance one phase manually.

Useful commands:

```bash
bbWorkflow install [workspace]   # payload only
bbWorkflow setup                 # pinned runtime, MCP source, Knowledge corpus, RAG index
bbWorkflow register [--refresh]  # Codex agents/skills and MCP servers
bbWorkflow migrate              # apply pending database migrations
bbWorkflow import-legacy        # import existing protocol and audit queue data
bbWorkflow run                   # advance one phase and process its Rust workflows
bbWorkflow audit:list            # inspect durable audit-unit status
bbWorkflow audit:list --protocol-id <id> # list every unit for one protocol
bbWorkflow audit:list --status in_progress # find units with active/resumable work
bbWorkflow audit:summary         # summarize unit and asset completion
bbWorkflow audit:summary --protocol-id <id> # summarize one protocol
bbWorkflow audit:run <unit-id>   # start or restart one unit by database ID
bbWorkflow audit:skip <unit-id> --reason "out of current scope" # resolve a blocked unit
bbWorkflow protocol:discover     # discover one actionable protocol
bbWorkflow protocol:prepare <id> # prepare the protocol scope and repositories
bbWorkflow repositories:prepare <id> # retry or verify repository preparation
bbWorkflow legacy:inspect        # read-only summary of legacy workspace data
bbWorkflow workflow:list         # inspect durable workflow runs
bbWorkflow workflow:show <id>    # inspect one run and its steps
bbWorkflow workflow:retry <id>   # resume a failed durable run
bbWorkflow knowledge:sync       # sync corpus and verify/rebuild the Rust index
bbWorkflow update [workspace]    # safe update
```

## Install from a source checkout

Clone this repository wherever convenient, then install the workflow payload with Cargo and Rust 1.99 or later:

```bash
./install.sh
node ./bin/cli.js bootstrap
```

Or pass an explicit workspace to `install.sh`. The installer refuses to overwrite an existing `.auditor` installation. Runtime setup provisions the external Immunefi MCP and audit-tool Python environments and builds the Knowledge index with Rust under the workspace. Codex registration renders agent/skill templates for the configured workspace, installs them, and reconciles same-named MCP servers; a stale registration is backed up and re-registered, while a current one is left unchanged. Registration also resolves the web/browser, Immunefi and Knowledge MCP capabilities by probing the enabled Codex MCP servers' tool lists (server names are arbitrary and need not be `brightdata`); an existing server that already provides a capability is reused, and the bundled Immunefi or Knowledge server is registered only when its capability is missing. Resolved server names are recorded in `config.env`, and those `[mcp_servers.<name>]` entries are atomically marked `required = true` with `default_tools_approval_mode = "approve"`. If a capability is missing or ambiguous, registration fails without writing partial config. Codex then refuses to start a session when a required server cannot initialize, each workflow phase re-checks stderr for omitted required servers, and before a phase starts the runtime re-probes the mapped servers and fails closed if one is missing, disabled, or no longer exposes its required tools.

After reviewing configuration, control the serial timer through the CLI:

```bash
node ./bin/cli.js start
node ./bin/cli.js stop
```

The timer waits five minutes after a run completes before starting the next one. It captures the current `PATH` when enabled. To advance one phase manually, use `node ./bin/cli.js run`.

## Protocol preparation and audit queue

A scheduled or manual run calls the Laravel Rust controller, which owns protocol selection and durable unit status in SQLite. It does one phase at a time:

1. **Prepare** the active protocol. It resolves the complete official scope, writes `scope/manifest.json`, deduplicates repositories into `scope/repos.tsv`, and lets the Rust workflow clone every verified repository into `repos/` with the pinned revision and a full checkout (complete repository: contracts, interfaces, libraries, docs, tests). It validates staged `audit-queue.tsv` rows, imports them into SQLite, and stops without running Pashov.
2. **Audit one queued unit.** It resumes an in-progress unit before selecting a pending unit, creates an isolated worktree under `runs/`, runs exactly one Pashov pass for the selected contract with an explicit file list and `--loop 1`, judges candidates, optionally builds a minimal PoC, validates and publishes the report, and marks the database unit `done` or `blocked`.

Inspect durable controller state with Laravel commands:

```bash
immunefy-workflow audit:list
immunefy-workflow workflow:list
immunefy-workflow workflow:show <run-id>
immunefy-workflow findings:list --protocol-id <db-id> --kind finding --severity high
immunefy-workflow findings:summary --protocol-id <db-id>
immunefy-workflow findings:triage <db-id> --status reviewed --note "<note>"
immunefy-workflow findings:backfill --workspace ~/.audit --dry-run
```

`findings:backfill` marks pre-0.4.10 reports as `schema_version=legacy`; when a completed unit's Pashov artifact is available it conservatively imports Pashov findings and leads as unconfirmed leads for triage instead of asserting severity or eligibility. `findings:triage` manages manual status (`new`, `reviewed`, `accepted`, `rejected`, `submitted`).

Add `--workspace <dir>` when the selected workspace is not the default.

When the queue is exhausted, the run clears `state/active-protocol`; the next run selects another protocol.

## Per-protocol outputs

The orchestrator discovers programs and assets dynamically. It stores work under `protocols/<project-id>/`, clones each verified repository once, and keys completed reports by asset ID, exact source commit, repository slug, and contract path so same-named contracts cannot overwrite one another. Scope-only and blocked runs do not count as completed coverage for a queued unit.

## Update

Update the installed workflow from this source checkout with Cargo and Rust 1.99 or later:

```bash
./update.sh
```

An alternate workspace can be passed as the first argument. In a git checkout, install and update select tracked payload paths and use their current working-tree contents; ignored and untracked files are excluded. Without a git checkout they copy the payload while excluding runtime artifacts such as `config.env`, `runs/`, `__pycache__`, Python bytecode, temporary files, and the generated setup/registration lockfiles. Dependency lockfiles remain part of the payload because runtime setup uses them to install pinned versions. Local edits are preserved, deleted files are not restored, files no longer shipped upstream are reported rather than deleted, and proposed replacements are written as `.new` files for review. After an update, rerun `bbWorkflow register` so runtime templates are reconciled for the configured workspace.

## Tests

Run the offline smoke test from the package checkout:

```bash
./tests/smoke.sh
```

The same suite runs through npm as `npm test`.

It installs into a temporary workspace and exercises template rendering, wrapper path handling, updater safety, repository preparation, and the queue lifecycle without touching the real workspace or any network service.
