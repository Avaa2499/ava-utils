# face-finder

Finds faces in a photo or video frame, and where each one is.

- **Depends on:** file-finder, camera-capture, screen-capturer (tier 1).
- **Depended by:** face-grouper, dedupe-planner.
- **Rules:**
  - It runs a small face-detection model locally. No photo ever leaves the machine.
  - It only finds where faces are; who they are is face-grouper and people.
  - It gives boxes with a confidence score and never changes the image.
