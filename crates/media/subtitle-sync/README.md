# subtitle-sync

Fixes subtitles that are out of time with the video, or gives times to text that has none.

- **Depends on:** media-converter, transcriber (tier 3).
- **Depended by:** nothing.
- **Predicted usefulness:** 5/10. Downloaded subtitles that drift, start late or jump after an ad break.
- **Rules:**
  - It syncs to the audio: it compares when the subtitles say someone talks with when transcriber hears speech, then shifts, stretches, or fixes section by section. That covers a constant offset, drift (frame-rate mismatch) and jumps (a different cut).
  - Text with no times (a script, lyrics) gets times from transcriber's per-word timestamps (forced alignment).
  - It always writes a new subtitle file and never changes the original.
