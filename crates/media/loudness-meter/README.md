# loudness-meter

Measures how loud audio is, overall and moment by moment, and where the silences are.

- **Depends on:** file-finder, mic-recorder (tier 1).
- **Depended by:** normaliser, silence-cutter.
- **Predicted usefulness:** 4/10. The measurement behind evening out volume and cutting silences.
- **Rules:**
  - It measures to the broadcast loudness standard (EBU R128), so "loud" means the same everywhere.
  - It decodes the audio to measure it (analysis, not header reading), so it is not part of metadata-probe.
  - It only measures; it never changes the file.
