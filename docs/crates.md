# Crates

Generated from [crate-list.md](crate-list.md) by `just crates`. Edit that file, not this one.

Each crate's name, what goes in → what comes out, and its dependencies. A crate's tier is one below the deepest crate it uses, so every arrow points down. No circular dependencies, unless absolutely necessary: then the loop is a declared feedback arrow, listed at the end.

## Tier 0: needs nothing but you or the machine

### file-finder

- **Description:** folder + filters (name, size, age, empty, broken link, odd permissions, names other systems can't take) → file paths
- **Depends on:** None.
- **Depended on by:** metadata-probe, hasher, scene-splitter, face-finder, text-extractor, loudness-meter, compression, document-converter, media-converter, file-mover, bulk-renamer, encrypter, player

### file-watcher

- **Description:** folders → paths that changed
- **Depends on:** None.
- **Depended on by:** metadata-probe, hasher, media-converter

### downloader

- **Description:** url → file
- **Depends on:** None.
- **Depended on by:** metadata-probe, text-extractor, compression, media-converter

### screen-capturer

- **Description:** nothing → screenshot or screen recording
- **Depends on:** None.
- **Depended on by:** face-finder, ocr, barcode-reader, media-converter

### mic-recorder

- **Description:** nothing → audio file
- **Depends on:** None.
- **Depended on by:** loudness-meter, transcriber, song-identifier

### camera-capture

- **Description:** nothing → photo or video file
- **Depends on:** None.
- **Depended on by:** metadata-probe, face-finder, barcode-reader, media-converter

### clipboard

- **Description:** "read", or text or an image → what is on the clipboard, or it is set
- **Depends on:** None.
- **Depended on by:** ocr

### mail-fetcher

- **Description:** mail account → raw messages
- **Depends on:** None.
- **Depended on by:** mail-parser

### mail-sender

- **Description:** message → sent
- **Depends on:** None.
- **Depended on by:** None.

### calendar

- **Description:** date range, or a new event → events, or the event added
- **Depends on:** None.
- **Depended on by:** threshold-watcher

### contacts

- **Description:** contact cards → names, emails, phone numbers
- **Depends on:** None.
- **Depended on by:** None.

### notes

- **Description:** text you write → stored notes
- **Depends on:** None.
- **Depended on by:** None.

### todo-list

- **Description:** tasks → stored tasks with due dates
- **Depends on:** None.
- **Depended on by:** threshold-watcher

### web-searcher

- **Description:** words → web results
- **Depends on:** None.
- **Depended on by:** None.

### system-sensor

- **Description:** nothing → cpu, memory, temperature
- **Depends on:** None.
- **Depended on by:** process-watchdog, threshold-watcher

### disk-usage

- **Description:** folder → size of every folder, biggest first
- **Depends on:** None.
- **Depended on by:** storage-report

### clock

- **Description:** schedules → ticks at set times; lists its schedules with their last result
- **Depends on:** None.
- **Depended on by:** threshold-watcher

### usb-watcher

- **Description:** nothing → drives plugged in or out
- **Depends on:** None.
- **Depended on by:** file-mover

### network-sensor

- **Description:** nothing → connection up or down, speed
- **Depends on:** None.
- **Depended on by:** threshold-watcher

### process-lister

- **Description:** nothing → running programs
- **Depends on:** None.
- **Depended on by:** process-watchdog

### hotkey-listener

- **Description:** key combos you set → "pressed" signal
- **Depends on:** None.
- **Depended on by:** None.

### weather-fetcher

- **Description:** place → forecast
- **Depends on:** None.
- **Depended on by:** threshold-watcher

### git-reader

- **Description:** repo folder → commits, branches, changes, or a summary of changes per day and per file
- **Depends on:** None.
- **Depended on by:** None.

### package-lister

- **Description:** nothing → installed packages and versions
- **Depends on:** None.
- **Depended on by:** update-checker

### log-reader

- **Description:** nothing → system log lines
- **Depends on:** None.
- **Depended on by:** crash-reporter

### bluetooth

- **Description:** nothing → paired and nearby devices, connected or not, battery level
- **Depends on:** None.
- **Depended on by:** threshold-watcher

### drive-health-reader

- **Description:** nothing → each drive's health readings
- **Depends on:** None.
- **Depended on by:** threshold-watcher

### firmware-lister

- **Description:** nothing → devices and their firmware versions
- **Depends on:** None.
- **Depended on by:** threshold-watcher

### trash-lister

- **Description:** nothing → files in the trash and when they were deleted
- **Depends on:** None.
- **Depended on by:** file-mover

### recent-files

- **Description:** nothing → recently opened files
- **Depends on:** None.
- **Depended on by:** None.

### audio-control

- **Description:** level or device → volume set, output switched
- **Depends on:** None.
- **Depended on by:** None.

### syncer

- **Description:** folders + devices → Syncthing set up, sync status, conflicts
- **Depends on:** None.
- **Depended on by:** None.

### power-control

- **Description:** action → sleep, shut down, restart
- **Depends on:** None.
- **Depended on by:** None.

## Tier 1

### metadata-probe

- **Description:** file → real type (from its first bytes), technical facts (length, codec, resolution), photo info (date taken, camera, gps), embedded tags (title, artist, album)
- **Depends on:** file-finder, file-watcher, downloader, camera-capture
- **Depended on by:** tagger, catalog

### hasher

- **Description:** file → content hash, or match / no match against an expected hash
- **Depends on:** file-finder, file-watcher
- **Depended on by:** duplicate-finder

### scene-splitter

- **Description:** video → scene start times
- **Depends on:** file-finder
- **Depended on by:** chapter-maker

### face-finder

- **Description:** image → face boxes
- **Depends on:** file-finder, camera-capture, screen-capturer
- **Depended on by:** face-grouper, dedupe-planner

### ocr

- **Description:** image → text
- **Depends on:** screen-capturer, clipboard
- **Depended on by:** keyword-extractor, text-embedder, invoice-reader, translator, document-index

### text-extractor

- **Description:** pdf/docx/html → plain text, word count, reading time
- **Depends on:** file-finder, downloader
- **Depended on by:** keyword-extractor, text-embedder, summariser, invoice-reader, secret-finder, translator, document-index

### loudness-meter

- **Description:** audio → loudness
- **Depends on:** file-finder, mic-recorder
- **Depended on by:** None.

### compression

- **Description:** archive, or files → list of what's inside, unpacked files, or a new archive (zip, tar, 7z, zst)
- **Depends on:** file-finder, downloader
- **Depended on by:** None.

### mail-parser

- **Description:** raw message → sender, subject, body, attachments
- **Depends on:** mail-fetcher
- **Depended on by:** keyword-extractor, text-embedder, summariser, attachment-saver, translator

### process-watchdog

- **Description:** programs + readings → "X crashed" or "X is using too much"
- **Depends on:** process-lister, system-sensor
- **Depended on by:** crash-reporter

### barcode-reader

- **Description:** image → barcode or QR contents
- **Depends on:** camera-capture, screen-capturer
- **Depended on by:** None.

### document-converter

- **Description:** documents → a new document (PDFs split, joined or filled; images into a PDF; one ebook format into another)
- **Depends on:** file-finder
- **Depended on by:** None.

### media-converter

- **Description:** image, video or audio + target (format, size, time range, or one frame) → new file (another format, a smaller image, a clip, a gif, a still, its separate streams, a copy without metadata, the same N dB louder or quieter, or with subtitles burned in)
- **Depends on:** file-finder, file-watcher, downloader, camera-capture, screen-capturer
- **Depended on by:** duplicate-finder, transcriber, song-identifier, subtitle-sync, translator, speaker-splitter, voice-identifier, catalog

### file-mover

- **Description:** files + action (copy, move, trash, delete) + destination → done; covers backups, importing from a new drive, emptying old trash
- **Depends on:** file-finder, usb-watcher, trash-lister
- **Depended on by:** storage-report

### bulk-renamer

- **Description:** files + pattern or new names → renamed files
- **Depends on:** file-finder
- **Depended on by:** None.

### encrypter

- **Description:** file + key → encrypted or decrypted file
- **Depends on:** file-finder
- **Depended on by:** None.

### update-checker

- **Description:** installed packages → available updates
- **Depends on:** package-lister
- **Depended on by:** updater, notifier

### player

- **Description:** file + start time (+ subtitles or lyrics if handed) → sound and picture
- **Depends on:** file-finder
- **Depended on by:** playback-log, visualiser, notifier

## Tier 2

### duplicate-finder

- **Description:** files → groups of copies: exact (same contents) or look-alike (images)
- **Depends on:** hasher, media-converter
- **Depended on by:** dedupe-planner, storage-report

### transcriber

- **Description:** audio → spoken text with times, or as a subtitle file (.srt)
- **Depends on:** media-converter, mic-recorder
- **Depended on by:** subtitle-sync, translator, chapter-maker, speaker-splitter, meeting-notes

### song-identifier

- **Description:** audio → title + artist
- **Depends on:** media-converter, mic-recorder
- **Depended on by:** music-info, tagger

### keyword-extractor

- **Description:** text → key words
- **Depends on:** text-extractor, ocr, mail-parser
- **Depended on by:** tagger, mail-sorter

### text-embedder

- **Description:** text → numbers capturing its meaning, for search by meaning
- **Depends on:** text-extractor, ocr, mail-parser
- **Depended on by:** document-index

### summariser

- **Description:** text, or many texts → short summary, or one digest grouped by label
- **Depends on:** text-extractor, mail-parser
- **Depended on by:** mail-sorter, text-to-speech, meeting-notes, notifier

### face-grouper

- **Description:** face boxes → "same person" groups
- **Depends on:** face-finder
- **Depended on by:** people

### attachment-saver

- **Description:** attachments → saved file paths
- **Depends on:** mail-parser
- **Depended on by:** None.

### crash-reporter

- **Description:** crashes → one report per crash
- **Depends on:** process-watchdog, log-reader
- **Depended on by:** notifier

### invoice-reader

- **Description:** text → amount, date, sender
- **Depends on:** ocr, text-extractor
- **Depended on by:** expense-log, warranty-tracker

### secret-finder

- **Description:** text → passwords and API keys left in files
- **Depends on:** text-extractor
- **Depended on by:** None.

### updater

- **Description:** available updates (you confirm) → installed
- **Depends on:** update-checker
- **Depended on by:** None.

### playback-log

- **Description:** what the player did → what you played, when, how far, where you skipped; what is unfinished and where; what gets skipped most; stats (most played, hours per week, yearly review, on this day)
- **Depends on:** player
- **Depended on by:** recommender

### visualiser

- **Description:** sound → moving visuals
- **Depends on:** player
- **Depended on by:** None.

## Tier 3

### subtitle-sync

- **Description:** subtitles or untimed text + the audio → subtitles timed to the speech
- **Depends on:** media-converter, transcriber
- **Depended on by:** None.

### translator

- **Description:** text or subtitles → the same in another language, timings kept; or just which language it is
- **Depends on:** transcriber, text-extractor, media-converter, ocr, mail-parser
- **Depended on by:** text-to-speech

### chapter-maker

- **Description:** scene times + spoken text → named chapters
- **Depends on:** scene-splitter, transcriber
- **Depended on by:** catalog

### music-info

- **Description:** title + artist → album cover, lyrics (time-synced where available)
- **Depends on:** song-identifier
- **Depended on by:** catalog

### tagger

- **Description:** file info → tags per file
- **Depends on:** metadata-probe, keyword-extractor, song-identifier
- **Depended on by:** catalog, document-index, photo-albums

### people

- **Description:** face groups + names you give → named people
- **Depends on:** face-grouper
- **Depended on by:** photo-albums

### dedupe-planner

- **Description:** groups of copies → which one to keep: by your rules for exact copies (backups never count), by quality for look-alike photos
- **Depends on:** duplicate-finder, face-finder
- **Depended on by:** None.

### storage-report

- **Description:** sizes + duplicates + what was deleted → what's eating your disk, what was freed
- **Depends on:** disk-usage, duplicate-finder, file-mover
- **Depended on by:** None.

### mail-sorter

- **Description:** message → folder
- **Depends on:** summariser, keyword-extractor
- **Depended on by:** None.

### expense-log

- **Description:** amounts → running list of spending, totals per category over any date range, receipt files for a range
- **Depends on:** invoice-reader
- **Depended on by:** threshold-watcher

### warranty-tracker

- **Description:** receipts → product + warranty end date
- **Depends on:** invoice-reader
- **Depended on by:** threshold-watcher

### speaker-splitter

- **Description:** spoken text + audio → who said what
- **Depends on:** transcriber, media-converter
- **Depended on by:** voice-identifier, meeting-notes

## Tier 4

### voice-identifier

- **Description:** audio, or speaker-splitter's segments → whose voice it is, or who says what with timestamps (enrolled voices only)
- **Depends on:** speaker-splitter, media-converter
- **Depended on by:** meeting-notes

### threshold-watcher

- **Description:** readings + your rules → signals ("battery under 10%", "cert expires in 30 days", "over budget", "meeting starts now")
- **Depends on:** clock, calendar, todo-list, bluetooth, system-sensor, network-sensor, weather-fetcher, drive-health-reader, firmware-lister, expense-log, warranty-tracker
- **Depended on by:** notifier

### catalog

- **Description:** file info → one list of all media
- **Depends on:** metadata-probe, media-converter, tagger, chapter-maker, music-info
- **Depended on by:** searcher, recommender

### document-index

- **Description:** text → full-text and by-meaning index of documents
- **Depends on:** text-extractor, ocr, text-embedder, tagger
- **Depended on by:** searcher

### photo-albums

- **Description:** tags + people + places → albums by person, place, date
- **Depends on:** tagger, people
- **Depended on by:** None.

### text-to-speech

- **Description:** text → spoken audio file
- **Depends on:** summariser, translator
- **Depended on by:** None.

## Tier 5

### meeting-notes

- **Description:** spoken text with named speakers → notes with action items
- **Depends on:** transcriber, summariser, speaker-splitter, voice-identifier
- **Depended on by:** None.

### searcher

- **Description:** list + your words, or an item ("more like this") → matches, by relevance, date or at random; keeps a log of past searches
- **Depends on:** catalog, document-index
- **Depended on by:** playlist-maker

### notifier

- **Description:** signals → desktop pop-up, including what's playing now
- **Depends on:** threshold-watcher, update-checker, crash-reporter, summariser, player
- **Depended on by:** None.

### recommender

- **Description:** log + list → suggestions, or things you own but never played
- **Depends on:** playback-log, catalog
- **Depended on by:** None.

## Tier 6

### playlist-maker

- **Description:** matches → ordered list
- **Depends on:** searcher
- **Depended on by:** None.

## Feedback arrows

Declared loops: one-way, never wait for an answer, fire only when something changed. They don't count towards tiers.

- helper library (any crate) ⇢ crash-reporter: "still working" stopped for a message this crate sent
