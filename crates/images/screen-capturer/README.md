# screen-capturer

Takes a screenshot or records the screen.

- **Takes:** what to capture (whole screen, one window, or an area) and whether to take a still or a recording.
- **Gives:** an image file, or a video file for a recording.
- **Uses:** nothing. It is a source (tier 0).
- **Rules:** it only captures when asked (a hotkey or a request), never on a timer. On Wayland the desktop asks the user for permission the first time; that is a system rule, not something the crate skips.
