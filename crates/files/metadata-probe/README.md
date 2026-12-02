# metadata-probe

Reads everything stored in any file's headers: its real type (from its first bytes, whatever its extension says), technical facts (length, codecs, resolution, frame rate, bitrate, audio channels), photo info (EXIF: date taken, camera, GPS) and embedded tags (title, artist, album).

- **Depends on:** file-finder, file-watcher, downloader, camera-capture (tier 1).
- **Depended by:** tagger, catalog, place-namer, photo-date-fixer.
- **Predicted usefulness:** 9/10. Almost everything media-related starts here, and it spots files whose extension lies.
- **Rules:**
  - It reads headers only and never decodes the whole file, so it is fast on huge files.
  - It never changes the file.
  - A file it cannot read gets "unreadable" plus the reason, never a guess.
  - An "only show problems" option lists just the unreadable files and the ones whose extension does not match their real type. It checks headers only; damage deep inside a video needs a full decode.
  - If a file has embedded tags, song-identifier does not need to listen to it.
