---
name: brightdata-web-priority
description: Use for any request requiring public web search, current internet facts, page fetching, research, scraping, or public-data extraction. Route through the configured web/browser MCP server and its tool contract; do not assume a server brand name.
---

# Configured web/browser MCP first for public web data

For public internet search, page retrieval, scraping, and current web research,
use the configured web/browser MCP server (the enabled server that exposes the
tool contract `scraping_browser_navigate`, `scraping_browser_get_text`,
`scraping_browser_network_requests`, and `web_fetch`) before any other web
mechanism. The server name is arbitrary; identify it by the available tools, not
by a hardcoded server name.

## Preparation output contract

For official scope preparation, the web/browser MCP server must produce outputs
the Rust controller can validate directly from Codex tool events:
`scraping_browser_network_requests` must report the successful assets request as
`[GET] https://immunefi.com/api/programs/<project-id>/assets/ => [200]`, and
`web_fetch` on that exact URL with `format` set to `text` must return result
text containing a JSON object with string fields `url` and `content`, where
`content` is the official assets JSON array. A server that exposes the tool
names but returns a different shape is not a valid preparation provider; report
the contract mismatch instead of inventing an inventory.

The assets request is fired asynchronously by the SPA. After
`scraping_browser_navigate`, call `scraping_browser_get_text` (or reload the
page) to let it finish loading, then call `scraping_browser_network_requests`;
if the assets line is not listed yet, repeat those calls up to three times
before concluding it is unavailable. Do not stop on a single early network
listing that lacks the request.

## Route the request

- To find information on the web, call `search_engine` or `search_engine_batch`
  when those tools are exposed by the configured server.
- To read a known URL, call `web_fetch`; for several URLs, call `scrape_batch` when suitable.
- For `immunefi.com` program pages (JavaScript single-page app): call
  `scraping_browser_navigate` on the exact program URL, then read
  `scraping_browser_get_text`; use `scraping_browser_network_requests` when you
  need the JSON endpoint behind the page. `web_fetch` and `scrape_batch`
  frequently time out there, and an `search_engine` hit for an Immunefi query is
  often an unrelated page. Neither is evidence that a program cannot be
  verified: go directly to the official program URL derived from the official
  project id and verify it in the browser.
- For structured information from a supported site, call `search_scrapers`,
  then `get_scraper_details`, then `run_scraper`. Check progress and results
  when the run is asynchronous.
- Use browser tools only when the task needs interaction such as clicking,
  typing, scrolling, or screenshots.

Make the configured web/browser MCP attempt first and wait for its result before
considering any other web mechanism. Do not call a native search in parallel
with it for the same request.

## Retry transient failures

- If a web/browser MCP search or fetch fails with a transient timeout,
  connection, availability, or server (5xx) error, retry the failed request
  once. For a batch result, retry only the failed items.
- Do not retry authentication, permission, invalid-input, or other clearly
  non-transient errors. A valid search with no useful results is not itself a
  transient failure; refine the query or use the user-authorized fallback path
  instead.
- If the retry also fails, stop and record the blocker with the failing tool and
  error. Do not keep retrying.

## Unavailable server

If the configured web/browser MCP tools are missing, disabled, report startup
failure, or still fail after the retry policy above, record a blocker naming the
missing capability and failing tool. Do not silently substitute native web
search or fetch tools. Use another web mechanism only when the user explicitly
authorizes it, and state which source/tool supplied the result.

When a web/browser MCP tool succeeds, use its results and cite the returned
source URLs. Never claim a particular vendor or server name was used unless the
session actually contains a call to that tool; report the tool name used.

Honor an explicit user request to use a different source or tool.
