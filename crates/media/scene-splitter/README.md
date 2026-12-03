# scene-splitter

Finds where each scene in a video starts (the cuts).

- **Depends on:** file-finder (tier 1).
- **Depended by:** chapter-maker.
- **Rules:**
  - It analyses the picture to find cuts. It is analysis, not conversion, so it is not part of media-converter.
  - It only reports times; it never cuts the file. Cutting a clip is media-converter's job.
