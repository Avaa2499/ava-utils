# camera-capture

Takes a photo or records video from a camera on this machine.

- **Depends on:** nothing (tier 0).
- **Depended by:** metadata-probe, face-finder, barcode-reader, media-converter.
- **Predicted usefulness:** 4/10.
- **Rules:**
  - Takes: which camera, and photo or video (with start and stop, or a length).
  - Gives: a photo file or a video file.
  - it only captures when asked, never on its own or on a timer.
  - It is for a webcam or other camera plugged into this machine; photos from a phone or a separate camera arrive as files through file-mover (import from a drive) or syncer.
