# tagger

Gives every file a set of tags from everything known about it ("holiday", "2024", "video", "tax", "jazz").

- **Depends on:** metadata-probe, keyword-extractor, song-identifier (tier 3). place-namer would feed places, but it was skipped.
- **Depended by:** catalog, document-index, photo-albums, related-finder.
- **Predicted usefulness:** 7/10. Makes "my tax stuff from 2024" or "jazz I haven't played" work across every file type without manual labels.
- **Rules:**
  - It combines what other crates found (dates and types, topics, song details) into one tag list per file, and owns that list.
  - The user can add or remove tags by hand; theirs always win over automatic ones.
  - Tags live in its own records, never written into the files.
