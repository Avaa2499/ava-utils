# photo-albums

Builds photo albums automatically, by person ("Sam"), by date ("June 2024") and by event ("Saturday at the beach"), alongside albums the user makes.

- **Depends on:** tagger, people (tier 4). place-namer would add albums by place, but it was skipped.
- **Depended by:** web-gallery, photo-book-maker, slideshow-maker.
- **Predicted usefulness:** 6/10. Thousands of photos become browsable; "photos of Sam from last summer" works.
- **Rules:**
  - Albums are lists pointing at photos; photos are never copied or moved into album folders.
  - The user's own albums are never changed by the automatic ones.
  - An event is a burst of photos close together in time, named by date unless the user renames it.
