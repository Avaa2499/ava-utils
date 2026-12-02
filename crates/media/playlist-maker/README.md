# playlist-maker

Builds an ordered playlist from search results ("upbeat songs I haven't heard this week", "every episode of X in order"), and learns from skips.

- **Depends on:** searcher (tier 6).
- **Depended by:** nothing; its list is handed to player by the wiring.
- **Predicted usefulness:** 6/10. Hands-off listening that improves over time; "put on something for working".
- **Rules:**
  - It orders by rules: shuffle, series order, energy flow, no artist twice in a row.
  - Learning from skips is a feedback loop across time: it takes playback-log's "most skipped" view as a plain input, handed in by the wiring from the last run. It never reads player or playback-log itself.
  - Playlists are saved as standard .m3u files, playable in any app.
