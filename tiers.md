# Module tiers

Each module: what goes in → what comes out. `←` lists the modules whose output it uses.
A module's tier is one below the deepest module it uses, so every arrow points down. No circles.

## Tier 0: needs nothing but you or the machine

- **file-finder**: folder + name pattern → file paths
- **file-watcher**: folders → paths that changed
- **downloader**: url → file
- **scanner**: paper → image file
- **screen-capturer**: nothing → screenshot image
- **mic-recorder**: nothing → audio file
- **camera-capture**: nothing → photo or video file
- **clipboard-reader**: nothing → copied text or image
- **rss-reader**: feed url → new item titles and links
- **mail-fetcher**: mail account → raw messages
- **calendar-reader**: calendar file → events
- **system-sensor**: nothing → cpu, memory, temperature
- **disk-usage**: folder → size of every folder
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
- **cert-fetcher**: domain → its certificate
- **public-ip**: nothing → your public address
- **firmware-lister**: nothing → devices and their firmware versions
- **trash-lister**: nothing → files in the trash and when they were deleted
- **timer-lister**: nothing → scheduled timers and their last result
- **recent-files**: nothing → recently opened files

## Tier 1

- **media-probe**: file → length, codec, resolution ← file-finder, file-watcher, downloader, camera-capture
- **hasher**: file → content hash ← file-finder, file-watcher
- **thumbnailer**: file → small preview image ← file-finder, file-watcher, camera-capture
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
- **mail-parser**: raw message → sender, subject, body, attachments ← mail-fetcher
- **link-checker**: links → dead links ← bookmark-reader, rss-reader
- **alarm**: events + time → "starts now" signal ← clock, calendar-reader
- **resource-alerter**: readings → "memory over 90%" signal ← system-sensor
- **big-file-finder**: folder sizes → largest folders ← disk-usage
- **transcoder**: file + format → new file ← file-finder
- **compressor**: files → archive file ← file-finder
- **backup**: files → copy on another drive ← file-finder, file-watcher
- **sharer**: file → share link ← file-finder
- **clipper**: file + start/end → short clip file ← file-finder
- **image-resizer**: image + size → smaller image ← file-finder, screen-capturer, camera-capture
- **usb-importer**: new drive → its photos and videos copied off ← usb-watcher
- **update-checker**: installed packages → available updates ← package-lister
- **log-filter**: log lines + your rules → errors and warnings ← log-reader
- **focus-tracker**: focused window over time → time spent per app ← window-lister
- **process-watchdog**: programs + readings → "X crashed" or "X is using too much" ← process-lister, system-sensor
- **network-alerter**: connection changes → "went offline" signal ← network-sensor
- **battery-alerter**: charge → "battery under 10%" signal ← battery-sensor
- **weather-alerter**: forecast → "rain at 15:00" signal ← weather-fetcher
- **git-stats**: commits → changes per day, per file ← git-reader
- **barcode-reader**: image → barcode or QR contents ← scanner, camera-capture, screen-capturer
- **colour-picker**: image → main colours ← file-finder, screen-capturer
- **metadata-stripper**: file → same file without gps and camera info ← file-finder, camera-capture
- **pdf-splitter**: pdf + pages → smaller pdfs ← file-finder
- **image-to-pdf**: images → one pdf ← scanner, file-finder
- **bluetooth-battery**: paired devices → headphone, mouse, controller charge ← bluetooth-lister
- **display-profiles**: screens → saved layouts to switch between ← monitor-lister
- **font-sheet**: fonts → one sample page per font ← font-lister
- **drive-health-alerter**: health readings → "this drive is failing" signal ← drive-health-reader
- **wifi-channel-picker**: nearby networks → least crowded channel ← wifi-scanner
- **key-expiry**: keys → "expires in 30 days" signal ← key-lister
- **cert-expiry**: certificate → days left, "renew soon" signal ← cert-fetcher
- **ip-change-alerter**: public address → "your address changed" signal ← public-ip
- **firmware-alerter**: firmware versions → "update available" signal ← firmware-lister
- **trash-emptier**: trash list → deletes what's older than N days ← trash-lister
- **timer-checker**: timers → the ones that failed last run ← timer-lister
- **stale-file-finder**: files + recent opens → files untouched for a year ← file-finder, recent-files
- **empty-folder-finder**: folders → empty ones ← file-finder
- **symlink-checker**: links → ones pointing at nothing ← file-finder
- **permission-checker**: files → odd owners or anyone-can-write ← file-finder
- **bad-name-finder**: names → ones other systems can't take (too long, odd characters) ← file-finder
- **bulk-renamer**: files + pattern → renamed files ← file-finder
- **pdf-form-filler**: pdf form + values → filled pdf ← file-finder
- **watermarker**: image + mark → marked image ← file-finder
- **ebook-converter**: ebook → other ebook format ← file-finder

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
- **gif-maker**: clip → gif ← clipper
- **crash-reporter**: errors + crashes → one report per crash ← log-filter, process-watchdog
- **focus-report**: time per app → daily report ← focus-tracker
- **face-blurrer**: image + face boxes → image with faces blurred ← face-finder
- **auto-crop**: image + face boxes → crop centred on the people ← face-finder
- **silence-trimmer**: audio + loudness → audio with the silences cut ← loudness-meter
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
- **audio-splitter**: long recording + loudness → one file per track, split at silences ← loudness-meter

## Tier 3

- **translator**: text + its language → text in another language ← language-detector, transcriber, text-extractor, subtitle-extractor
- **subtitle-maker**: spoken text with times → .srt file ← transcriber
- **chapter-maker**: scene times + spoken text → named chapters ← scene-splitter, transcriber
- **cover-art**: title + artist → album image ← song-identifier
- **lyrics-fetcher**: title + artist → lyrics ← song-identifier
- **tagger**: file info → tags per file ← media-probe, exif-reader, keyword-extractor, place-namer, song-identifier
- **people**: face groups + names you give → named people ← face-grouper
- **dedupe-planner**: duplicate groups → which copy to keep, by your rules ← duplicate-finder
- **mail-sorter**: message → folder ← spam-filter, summariser, keyword-extractor
- **expense-log**: amounts → running list of spending ← invoice-reader
- **speaker-splitter**: spoken text + audio → who said what ← transcriber, audio-extractor
- **meeting-notes**: spoken text → notes with action items ← transcriber, summariser
- **best-shot-picker**: look-alike groups + faces → sharpest photo per group ← similar-image-finder, face-finder
- **receipt-renamer**: invoice info → file renamed "2026-11-03 shop 12.40" ← invoice-reader
- **warranty-tracker**: receipts → product + warranty end date ← invoice-reader
- **album-splitter**: tracks + titles → named songs from one long rip ← audio-splitter, song-identifier

## Tier 4

- **catalog**: file info → one list of all media ← media-probe, thumbnailer, tagger, chapter-maker, cover-art
- **document-index**: text → full-text index of documents ← text-extractor, ocr, keyword-extractor, tagger
- **subtitle-translator**: .srt → .srt in another language ← subtitle-maker, translator
- **karaoke-maker**: lyrics + spoken times → lyrics timed to the song ← lyrics-fetcher, transcriber
- **photo-albums**: tags + people + places → albums by person, place, date ← tagger, people, place-namer
- **cleaner**: keep plan → deletes the extra copies (you confirm) ← dedupe-planner
- **mail-digest**: sorted mail → one daily summary ← mail-sorter
- **text-to-speech**: text → spoken audio file ← summariser, translator
- **budget-report**: spending → month totals per category ← expense-log
- **tax-pack**: a year of invoices + spending → one folder and a summary ← invoice-reader, expense-log
- **warranty-alerter**: end dates → "warranty ends next month" signal ← warranty-tracker
- **meeting-follow-up**: action items → drafted emails ← meeting-notes

## Tier 5

- **searcher**: list + your words → matches ← catalog, document-index
- **web-gallery**: albums → static web page ← photo-albums
- **notifier**: signals → desktop pop-up ← alarm, resource-alerter, network-alerter, battery-alerter, weather-alerter, update-checker, crash-reporter, drive-health-alerter, key-expiry, cert-expiry, ip-change-alerter, firmware-alerter, warranty-alerter, mail-digest, cleaner
- **storage-report**: sizes + duplicates + deletions → what's eating your disk, what was freed ← big-file-finder, duplicate-finder, cleaner
- **audiobook-maker**: spoken audio → chaptered audiobook file ← text-to-speech
- **dubber**: video + translated speech → dubbed video ← text-to-speech, subtitle-translator
- **slideshow-maker**: albums + songs → slideshow video ← photo-albums, cover-art
- **budget-alerter**: month totals → "over budget" signal ← budget-report
- **subtitle-burner**: video + translated subtitles → video with the subtitles in the picture ← subtitle-translator
- **photo-book-maker**: albums + best shots → printable pdf ← photo-albums, best-shot-picker
- **flashcard-maker**: translated subtitles → language flashcards ← subtitle-translator

## Tier 6

- **playlist-maker**: matches → ordered list ← searcher
- **player**: file + start time → sound and picture ← searcher, subtitle-translator, karaoke-maker
- **related-finder**: item → similar items ← searcher, tagger
- **search-history**: your searches → past queries ← searcher
- **random-pick**: matches → one random item ← searcher

## Tier 7

- **play-history**: "played X" → when you played what ← player
- **watch-progress**: "stopped X at 41:20" → where you stopped ← player
- **now-playing**: current track → shown to you or as a pop-up ← player
- **visualiser**: sound → moving visuals ← player
- **playlist-sharer**: playlist → share link ← playlist-maker, sharer
- **skip-tracker**: plays cut short → songs you always skip ← player

## Tier 8

- **recommender**: history + list → suggestions ← play-history, catalog
- **continue-watching**: stop points + list → unfinished items with resume times ← watch-progress, catalog
- **listening-stats**: history → most played, hours per week ← play-history
- **scrobbler**: plays → sent to a listening-log service ← play-history
- **year-in-review**: history + stop points → yearly summary ← play-history, watch-progress
- **habit-report**: plays + app time → when you watch, listen and work ← play-history, focus-tracker
- **unwatched-finder**: list + history → things you own but never played ← catalog, play-history
- **skip-pruner**: skipped songs → suggested removals from playlists ← skip-tracker
- **on-this-day**: history → "a year ago today you watched..." ← play-history
