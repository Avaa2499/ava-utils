# scene-splitter

Finds where each scene in a video starts (the cuts).

- **Depends on:** file-finder (tier 1).
- **Depended by:** chapter-maker.
- **Predicted usefulness:** 4/10. Input for automatic chapters, "jump to the next scene", picking good preview frames, and video editing (finding cut points).
- **Rules:**
  - It analyses the picture to find cuts. It is analysis, not conversion, so it is not part of media-converter.
  - It only reports times; it never cuts the file. Cutting a clip is media-converter's job.
