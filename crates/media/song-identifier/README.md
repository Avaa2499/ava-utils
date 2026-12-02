# song-identifier

Works out a song's title and artist from the sound itself.

- **Depends on:** media-converter (audio out of a video), mic-recorder (tier 2).
- **Depended by:** cover-art, lyrics-fetcher, tagger, album-splitter.
- **Predicted usefulness:** 5/10. Fixes music files named track01.mp3, and answers "what's this song playing right now".
- **Rules:**
  - A full file is matched with a local fingerprint (Chromaprint) against the free AcoustID and MusicBrainz databases. A short clip from the mic uses Shazam-style recognition (as SongRec does), which sends the fingerprint to Shazam's service. Only fingerprints go online, never the audio.
  - Files with usable embedded tags are skipped; metadata-probe already has them.
  - A low-confidence match is reported as "unsure" with the candidates, never as fact.
