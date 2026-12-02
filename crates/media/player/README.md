# player

Plays audio and video: picture, sound, and subtitles or lyrics if handed some.

- **Depends on:** file-finder (tier 1). Search results, subtitles (transcriber, translator) and synced lyrics (music-info) are handed in by the wiring.
- **Depended by:** playback-log, notifier, visualiser.
- **Predicted usefulness:** 8/10. "Play that video from the beach"; and what playback-log and the recommender learn from.
- **Rules:**
  - Decoding and sound output stay inside this one crate; a live picture-and-sound chain never hops between crates.
  - It takes a file plus a start time and never fetches its own resume point.
  - It reports what it does (played, paused, stopped at 41:20, skipped at 0:10) for playback-log to record, and keeps no history itself.
