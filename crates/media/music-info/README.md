# music-info

Given a song's title and artist, fetches its album cover and lyrics.

- **Depends on:** song-identifier (tier 3).
- **Depended by:** catalog, slideshow-maker, karaoke-maker.
- **Predicted usefulness:** 4/10. Covers for the music library; lyrics so the AI can answer "what's this song about".
- **Rules:**
  - Covers come from the Cover Art Archive (linked to song-identifier's MusicBrainz match). Lyrics come from a free lyrics database such as LRCLIB, which often has time-synced lyrics (to verify when building; if so, karaoke-maker may be unnecessary).
  - Only the title and artist go online, never the user's files.
  - It keeps what it fetched, so each song is looked up once.
