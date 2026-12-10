# Host integrations

The Rust runtime setup provisions the upstream Immunefi MCP server and registers the local Rust Knowledge RAG MCP server. It does not install or authorize third-party Codex plugins.

- A Bright Data MCP connection is preferred for current official program pages. The run prompt permits the available native web fallback and requires the fallback to be recorded.
- Codex CLI must be installed and authenticated before `immunefy-workflow run` is used.
- `uv`, Git, and Python 3.11 remain required for the upstream Immunefi MCP and audit-tool environments. Knowledge indexing and retrieval use Rust. The old setup, registration, audit-runner, timer, and Knowledge-sync script names forward to the Rust-backed CLI; legacy queue/repository helpers are not used by the new controller.
- The systemd timer is Linux/user-systemd specific; the manual runner remains available on other environments.

Do not place API keys or credentials in the package or repository. Configure external integrations through the host's supported secret and plugin configuration.
