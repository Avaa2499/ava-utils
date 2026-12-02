# metadata-probe

Reads everything stored in any file's headers: its real type (from its first bytes, whatever its extension says), technical facts (length, codecs, resolution, frame rate, bitrate, audio channels), photo info (EXIF: date taken, camera, GPS) and embedded tags (title, artist, album).

- **Depends on:** file-finder, file-watcher, downloader, camera-capture (tier 1).
- **Depended by:** broken-file-finder, tagger, catalog, place-namer, photo-date-fixer.
- **Predicted usefulness:** 9/10. Almost everything media-related starts here, and it spots files whose extension lies.
- **Rules:**
  - It reads headers only and never decodes the whole file, so it is fast on huge files.
  - It never changes the file.
  - A file it cannot read gets "unreadable" plus the reason, never a guess.
  - If a file has embedded tags, song-identifier does not need to listen to it.
