# speaker-splitter

Works out who said what in a recording, as anonymous speakers: Speaker 1, Speaker 2, with timestamps.

- **Depends on:** transcriber, media-converter (tier 3).
- **Depended by:** voice-identifier, meeting-notes.
- **Predicted usefulness:** 5/10. Transcripts of calls, meetings, interviews and podcasts become readable conversations.
- **Rules:**
  - It runs a speaker-separation model locally. Voices are biometric; nothing leaves the machine.
  - It only separates voices. Putting names on them is voice-identifier's job.
  - It splits and labels the existing transcript and never changes the words.
