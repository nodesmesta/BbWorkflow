---
name: brightdata-web-priority
description: Use for any request requiring public web search, current internet facts, page fetching, research, scraping, or public-data extraction. Route through the Bright Data MCP server first; use native web tools only when Bright Data is unavailable or a Bright Data call fails.
---

# Bright Data first for public web data

For public internet search, page retrieval, scraping, and current web research,
use Bright Data MCP before native web search or fetch tools.

## Route the request

- To find information on the web, call `search_engine` or `search_engine_batch`.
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
- Use Bright Data browser tools only when the task needs interaction such as
  clicking, typing, scrolling, or screenshots.

Make the Bright Data attempt first and wait for its result before considering a
native web tool. Do not call native search in parallel with Bright Data for the
same request.

## Retry transient failures

- If a Bright Data search or fetch fails with a transient timeout, connection,
  availability, or server (5xx) error, retry the failed request once before
  falling back. For a batch result, retry only the failed items.
- Do not retry authentication, permission, invalid-input, or other clearly
  non-transient errors. A valid search with no useful results is not itself a
  transient failure; refine the query or use the fallback path instead.
- If the retry also fails, use the fallback rules below. Do not keep retrying.

## Fallback

Use a native web search or fetch tool only if the Bright Data server is absent
from the current tool list, startup reports that it is unavailable, or an
appropriate Bright Data call still fails with an authentication, connection,
availability, timeout, or unusable-result error after the retry policy above.
Then use the native tool to finish the request and state which source/tool
supplied the result.

If a Bright Data tool succeeds, use its results and cite the returned source
URLs. Never claim Bright Data was used unless the session actually contains a
Bright Data tool call.

Honor an explicit user request to use a different source or tool.
