# clipboard

Reads what is on the clipboard, or puts something on it.

- **Depends on:** nothing (tier 0).
- **Depended by:** ocr.
- **Rules:**
  - Takes: "read", or text or an image to put on the clipboard.
  - Gives: what is on the clipboard (text or image), or confirmation that it was set.
  - It only reads when asked.
  - It never watches the clipboard in the background, because that would see every password the user copies.
  - Works on Wayland and X11.
  - Today setting an image takes `set image <media-type> <file>`. The planned command is `set image <file>`. It will get the image type from the file.
