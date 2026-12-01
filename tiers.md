# Module tiers

Each module: what goes in → what comes out. `←` lists the modules whose output it uses.
A module's tier is one below the deepest module it uses, so every arrow points down. No circles.
A module that takes a plain input (a file, a list of files, some text) lists only its usual sources. Anything that produces the same kind of input can be handed to it, e.g. names from invoice-reader into bulk-renamer.

## Tier 0: needs nothing but you or the machine

- **file-finder**: folder + filters (name, size, age, empty, broken link, odd permissions, names other systems can't take) → file paths
- **file-watcher**: folders → paths that changed
- **downloader**: url → file
- **scanner**: paper → image file
- **screen-capturer**: nothing → screenshot or screen recording
- **mic-recorder**: nothing → audio file
- **camera-capture**: nothing → photo or video file
- **clipboard-reader**: nothing → copied text or image
- **clipboard-writer**: text or image → put on the clipboard
- **rss-reader**: feed url → new item titles and links
- **mail-fetcher**: mail account → raw messages
- **mail-sender**: message → sent
- **calendar-reader**: calendar file → events
- **event-creator**: title + time → new calendar event
- **contacts**: contact cards → names, emails, phone numbers
- **notes**: text you write → stored notes
- **todo-list**: tasks → stored tasks with due dates
- **web-searcher**: words → web results
- **system-sensor**: nothing → cpu, memory, temperature
- **disk-usage**: folder → size of every folder, biggest first
- **clock**: nothing → current time, ticks at set times
- **bookmark-reader**: browser profile → bookmarks
- **usb-watcher**: nothing → drives plugged in or out
- **network-sensor**: nothing → connection up or down, speed
- **battery-sensor**: nothing → charge, charging or not
- **process-lister**: nothing → running programs
- **window-lister**: nothing → open windows, which one has focus
- **hotkey-listener**: key combos you set → "pressed" signal
- **weather-fetcher**: place → forecast
- **git-reader**: repo folder → commits, branches, changes
- **package-lister**: nothing → installed packages and versions
- **log-reader**: nothing → system log lines
- **bluetooth-lister**: nothing → paired and nearby devices
- **monitor-lister**: nothing → connected screens, resolution, position
- **font-lister**: nothing → installed fonts
- **drive-health-reader**: nothing → each drive's health readings
- **wifi-scanner**: nothing → nearby networks, channel, signal
- **key-lister**: nothing → ssh and gpg keys with expiry dates
- **cert-fetcher**: domain → its certificate and expiry date
- **public-ip**: nothing → your public address
- **firmware-lister**: nothing → devices and their firmware versions
- **trash-lister**: nothing → files in the trash and when they were deleted
- **timer-lister**: nothing → scheduled timers and their last result
- **recent-files**: nothing → recently opened files
- **audio-control**: level or device → volume set, output switched
- **power-control**: action → sleep, shut down, restart

## Tier 1

- **media-probe**: file → length, codec, resolution ← file-finder, file-watcher, downloader, camera-capture
- **hasher**: file → content hash ← file-finder, file-watcher
- **thumbnailer**: image or video + size → smaller image (a frame, for video) ← file-finder, file-watcher, camera-capture, screen-capturer
- **type-detector**: file → real type, read from its content ← file-finder, file-watcher, downloader
- **audio-extractor**: video → audio file ← file-finder, downloader
- **subtitle-extractor**: video → subtitle text with times ← file-finder, downloader
- **scene-splitter**: video → scene start times ← file-finder
- **exif-reader**: photo → date taken, camera, gps ← file-finder, camera-capture
- **face-finder**: image → face boxes ← file-finder, camera-capture, screen-capturer
- **ocr**: image → text ← scanner, screen-capturer, clipboard-reader
- **text-extractor**: pdf/docx/html → plain text ← file-finder, downloader
- **loudness-meter**: audio → loudness ← file-finder, mic-recorder
- **archive-lister**: zip/tar → list of files inside ← file-finder
- **extractor**: zip/tar → unpacked files ← file-finder, downloader
- **mail-parser**: raw message → sender, subject, body, attachments ← mail-fetcher
- **link-checker**: links → dead links ← bookmark-reader, rss-reader
- **process-watchdog**: programs + readings → "X crashed" or "X is using too much" ← process-lister, system-sensor
- **focus-tracker**: focused window over time → time spent per app ← window-lister
- **git-stats**: commits → changes per day, per file ← git-reader
- **barcode-reader**: image → barcode or QR contents ← scanner, camera-capture, screen-capturer
- **colour-picker**: image → main colours ← file-finder, screen-capturer
- **metadata-stripper**: file → same file without gps and camera info ← file-finder, camera-capture
- **pdf-splitter**: pdf + pages → smaller pdfs ← file-finder
- **image-to-pdf**: images → one pdf ← scanner, file-finder
- **transcoder**: file + format, optional start/end → new file (any format including gif, or a short clip) ← file-finder
- **compressor**: files → archive file ← file-finder
- **file-mover**: files + action (copy, move, trash, delete) + destination → done; covers backups, importing from a new drive, emptying old trash ← file-finder, usb-watcher, trash-lister
- **syncer**: folder + another device → kept the same on both ← file-watcher
- **sharer**: file (including a playlist) → share link ← file-finder
- **bulk-renamer**: files + pattern or new names → renamed files ← file-finder
- **watermarker**: image + mark → marked image ← file-finder
- **pdf-form-filler**: pdf form + values → filled pdf ← file-finder
- **ebook-converter**: ebook → other ebook format ← file-finder
- **encryptor**: file + key → encrypted or decrypted file ← file-finder
- **printer**: file → printed ← file-finder
- **update-checker**: installed packages → available updates ← package-lister
- **timer-checker**: timers → the ones that failed last run ← timer-lister
- **bluetooth-battery**: paired devices → headphone, mouse, controller charge ← bluetooth-lister
- **display-control**: screens + layout or brightness → applied; saved layouts to switch between ← monitor-lister
- **font-sheet**: fonts → one sample page per font ← font-lister
- **wifi-channel-picker**: nearby networks → least crowded channel ← wifi-scanner

## Tier 2

- **duplicate-finder**: hashes → groups of identical files ← hasher
- **transcriber**: audio → spoken text with times ← audio-extractor, mic-recorder
- **song-identifier**: audio → title + artist ← audio-extractor, file-finder
- **language-detector**: text → language ← text-extractor, ocr, subtitle-extractor, mail-parser
- **keyword-extractor**: text → key words ← text-extractor, ocr, mail-parser
- **summariser**: text → short summary ← text-extractor, mail-parser
- **place-namer**: gps → "Paris, France" ← exif-reader
- **face-grouper**: face boxes → "same person" groups ← face-finder
- **spam-filter**: message → spam or not ← mail-parser
- **attachment-saver**: attachments → saved file paths ← mail-parser
- **broken-file-finder**: file info → files that won't open or have the wrong extension ← media-probe, type-detector
- **normaliser**: audio + loudness → evened-out audio file ← loudness-meter
- **silence-cutter**: audio + loudness → silences removed, or one file per track split at them ← loudness-meter
- **crash-reporter**: crashes → one report per crash ← process-watchdog
- **face-blurrer**: image + face boxes → image with faces blurred ← face-finder
- **auto-crop**: image + face boxes → crop centred on the people ← face-finder
- **qr-opener**: QR contents → opens the link or saves the contact ← barcode-reader
- **searchable-pdf**: scanned pdf + text → pdf you can search ← image-to-pdf, ocr
- **invoice-reader**: text → amount, date, sender ← ocr, text-extractor
- **palette-maker**: colours → theme file ← colour-picker
- **reading-time**: text → minutes to read ← text-extractor
- **similar-image-finder**: previews → groups of look-alike photos ← thumbnailer
- **checksum-verifier**: hash + expected hash → match or not ← hasher
- **subtitle-sync**: subtitles + offset → shifted subtitles ← subtitle-extractor
- **photo-date-fixer**: photo dates → corrected file dates ← exif-reader
- **secret-finder**: text → passwords and API keys left in files ← text-extractor
- **updater**: available updates (you confirm) → installed ← update-checker

## Tier 3

- **translator**: text or subtitles + language → the same in another language, timings kept ← language-detector, transcriber, text-extractor, subtitle-extractor
- **chapter-maker**: scene times + spoken text → named chapters ← scene-splitter, transcriber
- **cover-art**: title + artist → album image ← song-identifier
- **lyrics-fetcher**: title + artist → lyrics ← song-identifier
- **tagger**: file info → tags per file ← media-probe, exif-reader, keyword-extractor, place-namer, song-identifier
- **people**: face groups + names you give → named people ← face-grouper
- **dedupe-planner**: duplicate groups → which copy to keep, by your rules (backups never count) ← duplicate-finder
- **storage-report**: sizes + duplicates + what was deleted → what's eating your disk, what was freed ← disk-usage, duplicate-finder, file-mover
- **mail-sorter**: message → folder ← spam-filter, summariser, keyword-extractor
- **expense-log**: amounts → running list of spending ← invoice-reader
- **warranty-tracker**: receipts → product + warranty end date ← invoice-reader
- **speaker-splitter**: spoken text + audio → who said what ← transcriber, audio-extractor
- **meeting-notes**: spoken text → notes with action items ← transcriber, summariser
- **best-shot-picker**: look-alike groups + faces → sharpest photo per group ← similar-image-finder, face-finder
- **album-splitter**: tracks + titles → named songs from one long rip ← silence-cutter, song-identifier

## Tier 4

- **subtitle-maker**: timed text → .srt file ← transcriber, translator
- **catalog**: file info → one list of all media ← media-probe, thumbnailer, tagger, chapter-maker, cover-art
- **document-index**: text → full-text index of documents ← text-extractor, ocr, keyword-extractor, tagger
- **karaoke-maker**: lyrics + spoken times → lyrics timed to the song ← lyrics-fetcher, transcriber
- **photo-albums**: tags + people + places → albums by person, place, date ← tagger, people, place-namer
- **mail-digest**: sorted mail → one daily summary ← mail-sorter
- **text-to-speech**: text → spoken audio file ← summariser, translator
- **flashcard-maker**: translated subtitles → language flashcards ← translator
- **budget-report**: spending → month totals per category ← expense-log
- **tax-pack**: a year of invoices + spending → one folder and a summary ← invoice-reader, expense-log
- **meeting-follow-up**: action items → drafted emails ← meeting-notes

## Tier 5

- **searcher**: list + your words → matches ← catalog, document-index
- **threshold-watcher**: readings + your rules → signals ("battery under 10%", "cert expires in 30 days", "over budget", "meeting starts now") ← clock, calendar-reader, system-sensor, network-sensor, battery-sensor, weather-fetcher, drive-health-reader, key-lister, cert-fetcher, public-ip, firmware-lister, budget-report, warranty-tracker
- **web-gallery**: albums → static web page ← photo-albums
- **photo-book-maker**: albums + best shots → printable pdf ← photo-albums, best-shot-picker
- **slideshow-maker**: albums + songs → slideshow video ← photo-albums, cover-art
- **subtitle-burner**: video + subtitles → video with the subtitles in the picture ← subtitle-maker
- **audiobook-maker**: spoken audio → chaptered audiobook file ← text-to-speech
- **dubber**: video + translated speech → dubbed video ← text-to-speech, translator

## Tier 6

- **player**: file + start time → sound and picture ← searcher, subtitle-maker, karaoke-maker
- **playlist-maker**: matches → ordered list ← searcher
- **related-finder**: item → similar items ← searcher, tagger
- **search-history**: your searches → past queries ← searcher
- **random-pick**: matches → one random item ← searcher

## Tier 7

- **playback-log**: what the player did → what you played, when, how far, where you skipped ← player
- **notifier**: signals → desktop pop-up, including what's playing now ← threshold-watcher, update-checker, crash-reporter, mail-digest, player
- **visualiser**: sound → moving visuals ← player

## Tier 8

- **recommender**: log + list → suggestions ← playback-log, catalog
- **continue-watching**: log + list → unfinished items with resume times ← playback-log, catalog
- **unwatched-finder**: list + log → things you own but never played ← catalog, playback-log
- **skip-tracker**: log → songs you always skip, suggested playlist removals ← playback-log
- **history-report**: plays + app time → most played, hours per week, yearly review, habits, "on this day" ← playback-log, focus-tracker
- **scrobbler**: plays → sent to a listening-log service ← playback-log
