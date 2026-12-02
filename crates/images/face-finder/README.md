# face-finder

Finds faces in a photo or video frame, and where each one is.

- **Depends on:** file-finder, camera-capture, screen-capturer (tier 1).
- **Depended by:** face-grouper, face-blurrer, auto-crop, best-shot-picker.
- **Predicted usefulness:** 6/10. Behind "every photo of X", blurring faces before sharing, cropping around people, and picking the photo where nobody blinked.
- **Rules:**
  - It runs a small face-detection model locally. No photo ever leaves the machine.
  - It only finds where faces are; who they are is face-grouper and people.
  - It gives boxes with a confidence score and never changes the image.
