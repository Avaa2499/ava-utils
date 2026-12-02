# voice-identifier

Says whose voice is speaking. One voice in: its name. Several voices in: timestamps with who says what.

- **Depends on:** speaker-splitter, media-converter (tier 4).
- **Depended by:** meeting-notes.
- **Predicted usefulness:** 5/10. Turns "Speaker 2" into "Sam" in every transcript, and answers "who is this?" for a single voice.
- **Rules:**
  - It only recognises voices the user has enrolled: a short sample plus a name, given by the user. It never names a voice from anywhere else.
  - Voiceprints are biometric: they stay on this machine, in its own records, and enrolling or deleting one is always the user's action.
  - A voice it is not sure about stays "Speaker N" with a confidence, never a guessed name.
  - For several voices it takes speaker-splitter's segments and names each one; for a single voice it matches the whole clip.
