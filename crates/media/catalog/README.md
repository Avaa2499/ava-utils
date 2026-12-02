# catalog

Keeps one list of all media (videos, music, photos) with everything known about each item: length, type, preview, tags, chapters, cover.

- **Depends on:** metadata-probe, media-converter, tagger, chapter-maker, music-info (tier 4).
- **Depended by:** searcher, recommender, continue-watching, unwatched-finder.
- **Predicted usefulness:** 8/10. What the searcher, the player, the AI and a GUI media library look things up in.
- **Rules:**
  - It combines what other crates found into one entry per file. It owns the combined list; the facts stay owned by the crates that made them, and it re-reads them when they change.
  - It owns the previews it keeps (made by media-converter).
  - No play history: that is playback-log's.
