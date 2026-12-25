# Immunefy Workflow — Laravel Rust application

This directory contains the Laravel Rust application and control plane. The npm launcher dispatches installation, updates, runtime provisioning, Codex registration, and audit workflows to its console commands. The installed shell entrypoints forward to this CLI; old queue and repository helpers remain in the source tree for migration reference and are omitted from new installs. The Rust app reads legacy workspace data during import and writes new audit artifacts only when an operator or the configured timer starts a unit.

## Development

Requires Rust 1.99 or later and Node.js 22.18 or later for the Inertia frontend.

```bash
cp .env.example .env
cargo run -- key:generate
cargo run -- migrate
npm install
npm run dev
```

The app uses SQLite by default. The npm CLI points it at `state/immunefy.sqlite` inside the selected workspace; direct development commands use `rust/storage/app/immunefy.sqlite`. Its schema covers protocols, immutable scope snapshots, assets, pinned repositories, contract-level audit units, audit attempts, reports, and Laravel's durable workflow store.

The package-managed `.auditor` updater is also available as a Laravel console command. From the repository checkout, run `cargo run -- package:update --package-root .. --workspace ~/.audit`. It uses tracked payload files in a source checkout and keeps local edits, deletions, and obsolete files intact; conflicting proposals are written as `.new` files.

Runtime provisioning and Codex registration are available through `setup:runtime --workspace ~/.audit` and `register:codex --workspace ~/.audit`. Registration accepts `--refresh` to back up and replace differing generated Codex agents or skills. Python remains for the pinned upstream Immunefi MCP and audit-tool environments; local Knowledge sync, indexing, and retrieval run in Rust. The old Python Knowledge provider is excluded from new installs.

## Discover one protocol

Run protocol discovery as a separate read-only research phase:

```bash
cargo run -- protocol:discover
cargo run -- queue:work
```

The workflow uses the configured Codex Immunefi MCP and bundled scout/orchestrator guidance to select one actionable current program. It records the selected official URLs, timestamp, rationale, and evidence in the protocol row, sets it active, and mirrors its ID to `state/active-protocol` for legacy compatibility. Discovery does not prepare scope or start an audit.

## Migration boundary

The importer reads scope manifests, pinned repositories, audit queues, report metadata, and unambiguously matched run-artifact directories without modifying legacy files. A queue unit represents one verified contract path for one official asset at one pinned commit. Legacy run folders are linked to units when their folder name identifies one unit; if it could refer to multiple historical commits, the artifacts remain untouched and are reported as unmatched. The legacy runner did not record exact per-attempt timestamps or statuses, so imported run rows label those details as inferred or unavailable.

After installing the payload, apply migrations and import an existing workspace with the CLI:

```bash
immunefy-workflow migrate --workspace ~/.audit
immunefy-workflow import-legacy --workspace ~/.audit
```

The importer reads source files without modifying them, keeps full immutable commits from `scope/repos.lock.tsv`, preserves queue attempts and statuses, and blocks legacy `done` rows whose report is missing or outside the expected asset/commit directory. Database changes commit atomically; malformed input rolls the import back. The importer also shares the legacy runner's `.audit.lock`, so it fails while a legacy audit is active. Stop the old timer before starting Rust audit workflows. A repository without a valid pinned commit is imported as unresolved and cannot be audited by the Rust runner. Address-only assets can instead use a complete, verified explorer-source snapshot prepared by the Rust scope workflow. The CLI records successful import in `state/.legacy-imported-v1` and refuses to start auditing detected legacy protocol data until it has been imported. A repeat import exits without changing database rows; to deliberately re-import, back up the database first and remove that marker.

## Prepare pinned repositories

For a protocol already imported into the database, prepare or verify its repository checkouts with:

```bash
cargo run -- repositories:prepare 3 --workspace ~/.audit
cargo run -- queue:work
```

The command creates one durable workflow per protocol and a recorded step per verified repository. It checks the origin and clean working tree before updating an existing checkout, uses detached exact commits, and performs a full repository checkout (sparse checkout is not supported; the legacy `sparse_paths` column must be empty). Unverified or unresolved mappings are left untouched.

For a newly discovered active protocol, use `protocol:prepare <db-id>` instead. That workflow resolves the current official scope, stages its manifest and queue separately, checks inventory counts and pinned target references, imports the validated files, prepares each verified repository, and validates the contract paths. It does not audit code or run Pashov.

The scope import targets only that protocol and remains available after the one-time legacy import marker exists. Scope or repository preparation refuses to overlap any `in_progress` audit unit, and audit claims refuse to overlap a preparation lease. Resume or resolve in-progress units before re-preparing. Units absent from the latest verified queue stay in SQLite as history, along with their prior run and report artifacts.

For an address-only asset whose complete verified source is available only through an explorer, scope preparation validates `SOURCE.json` against the exact asset chain and address and checks every source file's SHA-256. It creates a local immutable Git commit, publishes a versioned snapshot under `protocols/<project-id>/sources/`, and rewrites the queue to that exact commit. The ordinary repository and audit workflows then clone and inspect the snapshot just like a pinned project repository. The workflow does not run source build scripts.

## Run the next phase

Use the scheduler entry point to advance one phase at a time:

```bash
cargo run -- immunefy:run-next
cargo run -- queue:work
```

The command discovers a protocol when none is active, prepares the active protocol's current scope when needed, prepares or verifies its pinned repositories, then starts exactly one pending or interrupted audit unit. It prefers an `in_progress` unit so its durable workflow can resume before another unit starts. `schedule:work` invokes this command every five minutes and also recovers stranded workflow advances. Blocked preparation phases stop automatic dispatch; an operator can review the recorded blocker and retry with `protocol:prepare <db-id>` or `repositories:prepare <db-id>`. A queue with blocked units stays active and is not reported complete.

## Audit one unit

After importing, start an audit by database unit ID:

```bash
cargo run -- audit:run 42 --workspace ~/.audit
cargo run -- queue:work
```

Use `cargo run -- audit:list` to find database IDs and inspect unit state. Add `--protocol-id 3` to list one protocol without truncation, or filter it with `--status in_progress` or another queue status. `cargo run -- audit:summary --protocol-id 3` reports per-status totals and how many assets have only `done` or `skipped` units.

The command starts one durable Laravel workflow, uniquely keyed to the audit unit. It claims only that unit, checks the verified asset mapping and pinned repository commit, creates an isolated worktree under `protocols/<project-id>/runs/<workflow-id>/unit-<id>/`, runs the configured Knowledge sync and fingerprint check, then invokes Codex for that contract. The unit remains `in_progress` while the workflow is active; Laravel replays completed steps and resumes after worker restarts. Re-running `audit:run` while a workflow is active returns that workflow instead of starting a duplicate. Permanent failures mark the unit `blocked` so an operator can inspect and retry it.

If an operator cancels an audit workflow, Laravel marks its audit run `cancelled` and the unit `blocked` with the cancellation reason. Start a fresh attempt with `audit:run <unit-id>` after reviewing the interrupted run artifacts. This keeps the scheduler from starting another attempt while a cancelled step may still be finishing.

For a blocked unit that should not be audited again, use `audit:skip <unit-id> --reason "..."`. The command only accepts blocked units with no active workflow, records the operator reason, and lets the protocol queue progress.

Runtime setup writes the Codex and Knowledge provider paths to `.auditor/config.env`; `run` loads that configuration before starting durable workflows. Keep `schedule:work` running when operating the Rust application directly for automatic phase advancement and workflow recovery. Do not prune workflow records while they are needed for audit history.

The legacy timer and Rust queue do not yet share an atomic claim. Stop the legacy timer for a workspace before starting Rust audit workflows there, so both runners cannot select the same legacy queue unit concurrently.
