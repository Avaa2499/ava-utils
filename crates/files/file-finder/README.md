# file-finder

Lists the files in a folder that match a set of filters.

- **Depends on:** nothing (tier 0).
- **Depended by:** metadata-probe, hasher, scene-splitter, face-finder, text-extractor, loudness-meter, compression, document-converter, media-converter, file-mover, bulk-renamer, encrypter, player.
- **Rules:**
  - Takes: a folder, plus filters: name, size, age, empty, broken link, odd permissions, names other systems can't take.
  - Gives: a list of file paths.
  - Filters: only what can be read without opening the file (name, size, dates, entry type, permissions). Anything that needs the contents belongs to another crate (type-detector, broken-file-finder).
  - "Odd permissions" means writable by everyone or special mode bits. "Names other systems can't take" means names Windows cannot use or names that are not valid UTF-8.
