# Host integrations

The Rust runtime setup provisions the upstream Immunefi MCP server and registers the local Rust Knowledge RAG MCP server. It does not install or authorize third-party Codex plugins.

- Use the configured web/browser MCP connection (the enabled server exposing `scraping_browser_navigate`, `scraping_browser_network_requests`, and `web_fetch`) for current official program pages. The run prompt requires a failure to be reported as a blocker instead of silently substituting a native fallback. The provider must satisfy the web/browser output contract used by preparation: `scraping_browser_navigate` accepts `url`; `scraping_browser_network_requests` reports the successful assets request as `[GET] https://immunefi.com/api/programs/<project-id>/assets/ => [200]`; `web_fetch` accepts `url` and `format` (`text`) and returns result text containing a JSON object with string fields `url` and `content` where `content` is the assets JSON array. `bbWorkflow register` verifies required tool names and their required input properties; mismatched output shapes fail preparation explicitly.
- Codex CLI must be installed and authenticated before `immunefy-workflow run` is used.
- `uv`, Git, and Python 3.11 remain required for the upstream Immunefi MCP and audit-tool environments. Knowledge indexing and retrieval use Rust. The old setup, registration, audit-runner, timer, and Knowledge-sync script names forward to the Rust-backed CLI; legacy queue/repository helpers are not used by the new controller.
- The systemd timer is Linux/user-systemd specific; the manual runner remains available on other environments.

Do not place API keys or credentials in the package or repository. Configure external integrations through the host's supported secret and plugin configuration.
