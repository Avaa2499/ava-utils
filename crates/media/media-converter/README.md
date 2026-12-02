# media-converter

Turns one image, video or audio file into another: a different format, a different size, a clip, a gif, or a single frame.

- **Depends on:** file-finder, file-watcher, camera-capture, screen-capturer (tier 1).
- **Depended by:** similar-image-finder, catalog.
- **Predicted usefulness:** 9/10. Previews, resizing, format changes, clips and gifs all come from here.
- **Rules:**
  - It takes a file plus a target (format, size, time range, or "one frame") and writes a new file. It never changes the original.
  - For a video frame it picks one a little way in, not the first black frame.
  - It keeps no cache. A crate that wants previews kept (e.g. catalog) owns and stores them.
