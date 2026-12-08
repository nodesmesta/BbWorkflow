# Immunefy workflow

Reusable package for the scheduled Immunefi audit workflow. The existing live automation under `~/audit/BugBounty/Immunefi/tools` remains in place; this package is a structured installable source for a future rollout.

## Layout

- `package/.auditor/` is the payload copied into a target repository.
- `install.sh` installs that payload as `<target-repo>/.auditor`.
- `package/.auditor/prompts/`, `agents/`, `skills/`, and `pashov/` contain the reusable instructions and audit roles.
- `package/.auditor/providers/` and `dependencies/` contain the RAG implementation and pinned dependency locks.
- `package/.auditor/scripts/` separates installation, runtime setup, Codex registration, Knowledge sync, scheduled execution, and timer activation.
- `package/.auditor/systemd/` contains the optional continuous serial user timer definition (five-minute cooldown).

## Install later

```bash
./install.sh /path/to/target-repository
```

The installer refuses to replace an existing `.auditor` directory. It installs the local workflow payload only; it does not provision dependencies, register global Codex configuration, enable a timer, or alter the active Immunefi automation.

To update a previously installed package from this source tree:

```bash
./update.sh /path/to/target-repository
```

Updates replace only unchanged package-managed files. Local edits are preserved and the incoming version is written beside them as `.new` for review; run data and runtime configuration are retained. After reviewing a workflow update, run `register-codex.sh --refresh` to back up and refresh the Codex-global agent/skill copies.

After installation, provision the pinned runtimes and Knowledge index:

```bash
<target-repository>/.auditor/scripts/setup-runtime.sh
<target-repository>/.auditor/scripts/register-codex.sh
```

`setup-runtime.sh` provisions separate Python environments, checks out the pinned Immunefi MCP server, clones/syncs the historical corpus, and builds the index. `register-codex.sh` installs the workflow skills/agents and registers the two MCP servers without overwriting existing definitions. Use `register-codex.sh --refresh` only after reviewing updates; it backs up conflicting global skills/agents before replacing them. Review the generated `.auditor/config.env` and the prompt before enabling scheduled runs.

Run manually with:

```bash
<target-repository>/.auditor/scripts/run-audit.sh <target-repository>
```

Runs and reports are stored in `<target-repository>/.auditor/runs/`.

To opt into the package's continuous serial user timer after runtime setup (five-minute cooldown):

```bash
<target-repository>/.auditor/scripts/enable-user-timer.sh /path/to/target-repository
```

The timer installer creates a repository-specific systemd user unit and refuses to overwrite existing units.
