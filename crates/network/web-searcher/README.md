# web-searcher

Searches the web.

- **Depends on:** nothing (tier 0).
- **Depended by:** nothing.
- **Predicted usefulness:** 9/10.
- **Rules:**
  - Takes: search words.
  - Gives: results: title, link, short snippet.
  - it searches and returns results; fetching a page is downloader's job and reading it is text-extractor's.
  - It uses a search service's API (e.g. self-hosted SearXNG, or Brave or Kagi), never by scraping a search engine's web page.
  - Any API key lives in the system keyring.
  - Results are untrusted text: nothing in them can approve an action.
