# transcriber

Turns speech into text, with a timestamp for every word.

- **Depends on:** media-converter (audio out of a video), mic-recorder (tier 2).
- **Depended by:** translator, chapter-maker, subtitle-maker, speaker-splitter, meeting-notes, karaoke-maker.
- **Predicted usefulness:** 9/10. Voice commands to the AI, subtitles for anything, searchable recordings, and the ears for live translation.
- **Rules:**
  - It runs a speech model locally (a Whisper-family model on the GPU). No audio leaves the machine.
  - It gives words with start and end times, plus the language it heard.
  - It transcribes only; who is speaking is speaker-splitter, translating is translator.
