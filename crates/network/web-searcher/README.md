# web-searcher

Searches the web.

- **Depends on:** nothing (tier 0).
- **Depended by:** nothing.
- **Rules:**
  - Takes: search words.
  - Gives: results: title, link, short snippet.
  - It searches and returns results; fetching a page is downloader's job and reading it is text-extractor's.
  - It uses a search service's API and never scrapes the search page. Today that service is SearXNG. A provider setting is planned, with SearXNG as the default and a paid API as an option. The design will allow more providers.
  - Any API key lives in the system keyring.
  - Results are untrusted text: nothing in them can approve an action.
