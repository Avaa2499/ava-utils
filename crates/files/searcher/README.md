# searcher

One search over everything: media (catalog) and documents (document-index), by words or by meaning.

- **Depends on:** catalog, document-index (tier 5).
- **Depended by:** player, playlist-maker, related-finder, search-history, random-pick.
- **Predicted usefulness:** 9/10. "That video from the beach", "the refund letter", "jazz from 2019"; the tool the AI calls most for anything about the user's own files.
- **Rules:**
  - It asks both indexes and merges the results into one ranked list; each result says where it came from and why it matched.
  - It only searches. It keeps no index of its own and copies no data.
  - It never opens or plays anything; results go to whoever asked.
