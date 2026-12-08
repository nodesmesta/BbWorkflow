# Host integrations

The runtime setup provisions the local Immunefi MCP server and Knowledge RAG MCP server. It does not install or authorize third-party Codex plugins.

- A Bright Data MCP connection is preferred for current official program pages. The run prompt permits the available native web fallback and requires the fallback to be recorded.
- Codex CLI must be installed and authenticated before `scripts/run-audit.sh` is used.
- `uv`, Git, and Python 3.11 are required for `scripts/setup-runtime.sh`.
- The systemd timer is Linux/user-systemd specific; the manual runner remains available on other environments.

Do not place API keys or credentials in the package or repository. Configure external integrations through the host's supported secret and plugin configuration.
