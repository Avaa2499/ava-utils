# playback-log

Records what the player did: what was played, when, how far, and where it was skipped or stopped.

- **Depends on:** player (tier 2).
- **Depended by:** history-report, scrobbler, recommender.
- **Predicted usefulness:** 7/10. The memory behind "continue watching", "what was that song yesterday", and everything that learns taste.
- **Rules:**
  - It owns play history: the only writer, anyone reads. Writing a record never triggers anything.
  - It records only what player reports; nothing is guessed.
  - An "unfinished" view lists what was stopped part-way, with where (continue watching). The wiring hands those resume times to player.
  - A "most skipped" view lists the songs the user keeps skipping. playlist-maker learns from it as a plain input from the last run.
  - The user can delete any entry or all of it, and history-based crates forget it too.
