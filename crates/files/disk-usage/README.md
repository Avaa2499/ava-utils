# disk-usage

Measures what takes up space.

- **Depends on:** nothing (tier 0).
- **Depended by:** storage-report.
- **Predicted usefulness:** 6/10.
- **Rules:**
  - Takes: a folder.
  - Gives: the size of every folder under it, biggest first, plus how full each drive is.
  - it measures when asked, never in the background.
  - A hard-linked file is counted once.
  - It stays on one drive unless told to cross into others, so a mounted network share is never crawled by accident.
