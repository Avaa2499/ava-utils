# screen-capturer

Takes a screenshot or records the screen.

- **Depends on:** nothing (tier 0).
- **Depended by:** face-finder, ocr, barcode-reader, media-converter.
- **Predicted usefulness:** 7/10.
- **Rules:**
  - Takes: what to capture (whole screen, one window, or an area) and whether to take a still or a recording.
  - Gives: an image file, or a video file for a recording.
  - it only captures when asked (a hotkey or a request), never on a timer.
  - On Wayland the desktop asks the user for permission the first time; that is a system rule, not something the crate skips.
