# Crate tiers

Each crate: what goes in → what comes out. `←` lists the crates whose output it uses.
A crate's tier is one below the deepest crate it uses, so every arrow points down. No circles.
A crate that takes a plain input (a file, a list of files, some text) lists only its usual sources. Anything that produces the same kind of input can be handed to it, e.g. names from invoice-reader into bulk-renamer.

## Tier 0: needs nothing but you or the machine

- **file-finder**: folder + filters (name, size, age, empty, broken link, odd permissions, names other systems can't take) → file paths
- **file-watcher**: folders → paths that changed
- **downloader**: url → file
- **screen-capturer**: nothing → screenshot or screen recording
- **mic-recorder**: nothing → audio file
- **camera-capture**: nothing → photo or video file
- **clipboard**: "read", or text or an image → what is on the clipboard, or it is set
- **mail-fetcher**: mail account → raw messages
- **mail-sender**: message → sent
- **calendar**: date range, or a new event → events, or the event added
- **contacts**: contact cards → names, emails, phone numbers
- **notes**: text you write → stored notes
- **todo-list**: tasks → stored tasks with due dates
- **web-searcher**: words → web results
- **system-sensor**: nothing → cpu, memory, temperature
- **disk-usage**: folder → size of every folder, biggest first
- **clock**: schedules → ticks at set times; lists its schedules with their last result
- **usb-watcher**: nothing → drives plugged in or out
- **network-sensor**: nothing → connection up or down, speed
- **process-lister**: nothing → running programs
- **hotkey-listener**: key combos you set → "pressed" signal
- **weather-fetcher**: place → forecast
- **git-reader**: repo folder → commits, branches, changes, or a summary of changes per day and per file
- **package-lister**: nothing → installed packages and versions
- **log-reader**: nothing → system log lines
- **bluetooth**: nothing → paired and nearby devices, connected or not, battery level
- **drive-health-reader**: nothing → each drive's health readings
- **firmware-lister**: nothing → devices and their firmware versions
- **trash-lister**: nothing → files in the trash and when they were deleted
- **recent-files**: nothing → recently opened files
- **audio-control**: level or device → volume set, output switched
- **syncer**: folders + devices → Syncthing set up, sync status, conflicts
- **power-control**: action → sleep, shut down, restart

## Tier 1

- **metadata-probe**: file → real type (from its first bytes), technical facts (length, codec, resolution), photo info (date taken, camera, gps), embedded tags (title, artist, album) ← file-finder, file-watcher, downloader, camera-capture
- **hasher**: file → content hash, or match / no match against an expected hash ← file-finder, file-watcher
- **scene-splitter**: video → scene start times ← file-finder
- **face-finder**: image → face boxes ← file-finder, camera-capture, screen-capturer
- **ocr**: image → text ← screen-capturer, clipboard
- **text-extractor**: pdf/docx/html → plain text, word count, reading time ← file-finder, downloader
- **loudness-meter**: audio → loudness ← file-finder, mic-recorder
- **compression**: archive, or files → list of what's inside, unpacked files, or a new archive (zip, tar, 7z, zst) ← file-finder, downloader
- **mail-parser**: raw message → sender, subject, body, attachments ← mail-fetcher
- **process-watchdog**: programs + readings → "X crashed" or "X is using too much" ← process-lister, system-sensor
- **barcode-reader**: image → barcode or QR contents ← camera-capture, screen-capturer
- **document-converter**: documents → a new document (PDFs split, joined or filled; images into a PDF; one ebook format into another) ← file-finder
- **media-converter**: image, video or audio + target (format, size, time range, or one frame) → new file (another format, a smaller image, a clip, a gif, a still, its separate streams, a copy without metadata, the same N dB louder or quieter, or with subtitles burned in) ← file-finder, file-watcher, downloader, camera-capture, screen-capturer
- **file-mover**: files + action (copy, move, trash, delete) + destination → done; covers backups, importing from a new drive, emptying old trash ← file-finder, usb-watcher, trash-lister
- **bulk-renamer**: files + pattern or new names → renamed files ← file-finder
- **encrypter**: file + key → encrypted or decrypted file ← file-finder
- **update-checker**: installed packages → available updates ← package-lister
- **player**: file + start time (+ subtitles or lyrics if handed) → sound and picture ← file-finder

## Tier 2

- **duplicate-finder**: files → groups of copies: exact (same contents) or look-alike (images) ← hasher, media-converter
- **transcriber**: audio → spoken text with times, or as a subtitle file (.srt) ← media-converter, mic-recorder
- **song-identifier**: audio → title + artist ← media-converter, mic-recorder
- **keyword-extractor**: text → key words ← text-extractor, ocr, mail-parser
- **text-embedder**: text → numbers capturing its meaning, for search by meaning ← text-extractor, ocr, mail-parser
- **summariser**: text, or many texts → short summary, or one digest grouped by label ← text-extractor, mail-parser
- **face-grouper**: face boxes → "same person" groups ← face-finder
- **attachment-saver**: attachments → saved file paths ← mail-parser
- **crash-reporter**: crashes → one report per crash ← process-watchdog, log-reader
- **invoice-reader**: text → amount, date, sender ← ocr, text-extractor
- **secret-finder**: text → passwords and API keys left in files ← text-extractor
- **updater**: available updates (you confirm) → installed ← update-checker
- **playback-log**: what the player did → what you played, when, how far, where you skipped; what is unfinished and where; what gets skipped most; stats (most played, hours per week, yearly review, on this day) ← player
- **visualiser**: sound → moving visuals ← player

## Tier 3

- **subtitle-sync**: subtitles or untimed text + the audio → subtitles timed to the speech ← media-converter, transcriber
- **translator**: text or subtitles → the same in another language, timings kept; or just which language it is ← transcriber, text-extractor, media-converter, ocr, mail-parser
- **chapter-maker**: scene times + spoken text → named chapters ← scene-splitter, transcriber
- **music-info**: title + artist → album cover, lyrics (time-synced where available) ← song-identifier
- **tagger**: file info → tags per file ← metadata-probe, keyword-extractor, song-identifier
- **people**: face groups + names you give → named people ← face-grouper
- **dedupe-planner**: groups of copies → which one to keep: by your rules for exact copies (backups never count), by quality for look-alike photos ← duplicate-finder, face-finder
- **storage-report**: sizes + duplicates + what was deleted → what's eating your disk, what was freed ← disk-usage, duplicate-finder, file-mover
- **mail-sorter**: message → folder ← summariser, keyword-extractor
- **expense-log**: amounts → running list of spending, totals per category over any date range, receipt files for a range ← invoice-reader
- **warranty-tracker**: receipts → product + warranty end date ← invoice-reader
- **speaker-splitter**: spoken text + audio → who said what ← transcriber, media-converter

## Tier 4

- **voice-identifier**: audio, or speaker-splitter's segments → whose voice it is, or who says what with timestamps (enrolled voices only) ← speaker-splitter, media-converter
- **threshold-watcher**: readings + your rules → signals ("battery under 10%", "cert expires in 30 days", "over budget", "meeting starts now") ← clock, calendar, todo-list, bluetooth, system-sensor, network-sensor, weather-fetcher, drive-health-reader, firmware-lister, expense-log, warranty-tracker
- **catalog**: file info → one list of all media ← metadata-probe, media-converter, tagger, chapter-maker, music-info
- **document-index**: text → full-text and by-meaning index of documents ← text-extractor, ocr, text-embedder, tagger
- **photo-albums**: tags + people + places → albums by person, place, date ← tagger, people
- **text-to-speech**: text → spoken audio file ← summariser, translator

## Tier 5

- **meeting-notes**: spoken text with named speakers → notes with action items ← transcriber, summariser, speaker-splitter, voice-identifier
- **searcher**: list + your words, or an item ("more like this") → matches, by relevance, date or at random; keeps a log of past searches ← catalog, document-index
- **notifier**: signals → desktop pop-up, including what's playing now ← threshold-watcher, update-checker, crash-reporter, summariser, player
- **recommender**: log + list → suggestions, or things you own but never played ← playback-log, catalog

## Tier 6

- **playlist-maker**: matches → ordered list ← searcher

## Feedback arrows

Declared loops, allowed by the README's circle rules: one-way, never wait for an answer, fire only when something changed. They don't count towards tiers.

- helper library (any crate) ⇢ crash-reporter: "still working" stopped for a message this crate sent
