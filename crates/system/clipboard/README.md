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
  - Use `set image <file>` to copy an image. The command detects the media type from the file contents. It supports BMP, GIF, JPEG, PNG, PNM, QOI, TIFF and WebP.
