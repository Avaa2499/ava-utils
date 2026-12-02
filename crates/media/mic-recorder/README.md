# mic-recorder

Records audio from a microphone.

- **Depends on:** nothing (tier 0).
- **Depended by:** loudness-meter, transcriber, song-identifier.
- **Predicted usefulness:** 5/10.
- **Rules:**
  - Takes: which microphone, plus start and stop (or a length).
  - Gives: an audio file.
  - it only records when asked, never on its own or on a timer.
  - It records and saves; cleaning up the sound (normaliser, silence-cutter) and turning speech into text (transcriber) are other crates.
