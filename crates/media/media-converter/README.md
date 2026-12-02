# media-converter

Turns one image, video or audio file into another: a different format, a different size, a clip, a gif, a single frame, or its separate streams (e.g. a silent video, its audio, its subtitles).

- **Depends on:** file-finder, file-watcher, downloader, camera-capture, screen-capturer (tier 1).
- **Depended by:** similar-image-finder, catalog, transcriber, song-identifier, speaker-splitter, language-detector, subtitle-sync, translator.
- **Predicted usefulness:** 9/10. Previews, resizing, format changes, clips and gifs all come from here.
- **Rules:**
  - It takes a file plus a target (format, size, time range, or "one frame") and writes a new file. It never changes the original.
  - For a video frame it picks one a little way in, not the first black frame.
  - It can split a file into its streams: the video without sound, each audio track, and each subtitle track (with its timestamps, as .srt) as its own file. It extracts what is there and never fixes timing; that is subtitle-sync's job.
  - A "drop metadata" option writes the copy without GPS location, camera details and other embedded info, for sharing.
  - A "change volume by N dB" option. Normalising is loudness-meter's measurement handed to this option by the wiring; media-converter never calls loudness-meter itself.
  - Time ranges can also be removed ("keep everything except these ranges") or used as split points (one file per piece). Trimming silences is loudness-meter's silence times handed to this by the wiring.
  - A "burn in" option draws a subtitle file permanently into the picture (for players that cannot show subtitle files). Adding subtitles as a switchable track is part of stream handling. The subtitle file is handed in by the wiring.
  - It keeps no cache. A crate that wants previews kept (e.g. catalog) owns and stores them.
