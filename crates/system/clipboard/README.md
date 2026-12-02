# clipboard

Reads what is on the clipboard, or puts something on it.

- **Takes:** "read", or text or an image to put on the clipboard.
- **Gives:** what is on the clipboard (text or image), or confirmation that it was set.
- **Uses:** nothing. It is a source (tier 0).
- **Rules:** it only reads when asked. It never watches the clipboard in the background, because that would see every password the user copies. Works on Wayland and X11.
