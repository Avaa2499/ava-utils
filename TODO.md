# TODO

Honest triage from a full read-only review (2026-12). Ordered by priority: P0 = fix first,
P4 = only if it stops being annoying.

**Rule for this phase: finish and converge, do not expand.** Add no new features or content until P0–P2 are done. This includes new crates, commands, settings, options, GUI elements and docs for planned work. A change that a bug or stability needs is a bugfix, not a feature, even when it needs a new crate or a new setting.

## Where things stand (2026-12-10)

- 51 crates are built and wired into the program; `just test` passes all 896 tests
  (2026-12-10). The GUI
  (`au gui`) has steps 1–4 of [docs/gui.md](docs/gui.md) done.
- The Codex queue is stopped and stays stopped until P0–P2 are done. 34 crates are left in
  `.claude/agents-kit/queue.txt`; nothing is half-built.
- Housekeeping is done. The project docs are rewritten; the crate READMEs are next.
- Three read-only reviews (2026-12-09) were validated line by line against `73fa5fe` on
  2026-12-10. Their confirmed findings are folded into items 1–10 below or added as items
  29–67; every item links the code it is about. Dropped as wrong: `secret-finder` mislabels
  Stripe keys (its test passes), drive-health wear reads the worst value (it reads the current
  one, per the UDisks2 interface XML), drive-health passing options to the NVMe call (it takes
  them), clock firing every missed tick after suspend (Linux cancels the timer on resume, so the
  missed policy runs), crash-reporter's kernel tag mismatch, `cards` accepting `P1WT1H`, and the
  GUI's temp file colliding across processes (its name has the pid). Items 1–10 were not re-run, only re-read.
- The same three reviews were compared with this file again on 2026-12-14, against `f4fc7a7`.
  What the first pass missed is added to items 2–4, 8, 10, 33, 36, 38, 46, 57, 58, 63, 64, 66 and
  67, and as item 68. Dropped as wrong: message-rate's `due - Instant::now()` panicking (it
  gives 0 on rustc 1.100), and media-converter's output cap hanging ffmpeg (the pipe closes at
  the cap; what is left of it is in item 58).

## P0 — Correctness and safety

1. **Done 2026-12-14 (Ava's decision).** The visitor asks for a yes only for the four
   commands marked permanent. The GUI passes the answer from its confirmation box.

   A program running as the same user can send jobs directly to a crate's socket without a
   yes. There is no guard against this.
2. **Done 2026-12-14 (Ava's decision).** The GUI's yes is enough for `file-mover delete`.
   The terminal still refuses it if stdin is not a terminal.
3. **Done 2026-12-16.** `emit` no longer drops results. When 1000 wait for "done", it waits
   until an ack frees a slot or the job stops. The pending lock is released before the socket send.
   Still open, separate: the crate-side socket has no write timeout
   ([lib/au-core/src/serve.rs:159](crates/lib/au-core/src/serve.rs#L159)), so a visitor that hangs
   with its socket open blocks `write_all` with no time limit. Nothing sets the stop flag then.
4. **Done 2026-12-16.** Arguments follow POSIX double-quote rules, so `C:\path` and regexes keep
   their backslashes. `hint()` strips the command only as a whole word.
5. **Done 2026-12-10.** Unbounded name-conflict loops: `file-mover` `target()`
   ([files/file-mover/src/jobs.rs:306](crates/files/file-mover/src/jobs.rs#L306)) and `encrypter`'s
   output name ([files/encrypter/src/jobs.rs:74](crates/files/encrypter/src/jobs.rs#L74)) now stop
   after 10,000 names with their existing "no free … name" error.
6. **Done 2026-12-14.** While a crashed crate was shutting down, its socket could still accept a
   connection. Recovery treated the crate as alive and skipped recording the crash. The job
   failed with "connection refused" after 10 seconds. This could happen in normal use.
   [Recovery](crates/lib/au-core/src/locks.rs#L359) now needs a reply to its hello before it
   treats the crate as alive. [Test cleanup](crates/app/ava-utils/tests/common/mod.rs#L22)
   now stops only the `__serve` process for that test. The test
   [`the_fifth_crash_in_ten_minutes_is_not_restarted`](crates/app/ava-utils/tests/crash.rs#L92)
   failed in 1 of 100 runs before the fix and 0 of 260 after it.
7. **Syncer: three open points.** The official API review, the isolated Syncthing 2.1.7 lab
   and the test with Ava's phone (2026-12-14) all passed. See the
   [lab notes and script](docs/syncer-check.md).
   - Prevent lost changes when another program edits Syncthing config at the same time.
   - Read conflict names from the right filesystem when Syncthing runs on another computer.
   - Report when a config change needs a Syncthing restart.
8. **Decide the sha2 story**: `hasher` and `todo-list` use different `sha2` versions (0.11 vs
   0.10). Today: 0.11 in [hasher](crates/files/hasher/Cargo.toml) and
   [attachment-saver](crates/mail/attachment-saver/Cargo.toml); 0.10 in
   [todo-list](crates/planning/todo-list/Cargo.toml), [encrypter](crates/files/encrypter/Cargo.toml),
   [camera-capture](crates/media/camera-capture/Cargo.toml) and
   [crash-reporter](crates/system/crash-reporter/Cargo.toml) and
   [downloader](crates/network/downloader/Cargo.toml). Downloader now uses `sha2` 0.10 for
   fingerprints (Ava's decision). Its TLS stack still uses `ring`.
   Unify (workspace dependency). Same for `zip`: 8 in
   [compression](crates/files/compression/Cargo.toml), 9.9 in
   [text-extractor](crates/text/text-extractor/Cargo.toml); both are compiled in. In all,
   `Cargo.lock` has 858 packages, 53 of them in more than one version, mostly through other
   packages.
9. **Done 2026-12-16.** A status that cannot be read shows as an error with its message. Job output
   keeps only its last 20,000 bytes as it arrives.
10. **Done 2026-12-16.** A drop guard ends a panicking job thread as failed. Poisoned job locks are
    recovered, and `refresh_job` copies values out before it sets Slint properties.

Added 2026-12-10 from the reviews (data loss, safety, wedged crates):

29. **Done 2026-12-14.** GUI confirmation stores the crate and command line. Changing the
    crate, picking a command or navigating away cancels it.
30. **Lost updates on notes, contacts, calendar and todo data.** (Done 2026-12-16: identity holds device,
    inode, size, mtime and ctime in ns; old 2-field journals still read; notes checks the source before
    it publishes; calendar and todo-list store the identity and check it before the rename. Their
    recovery after a crash does not check it.) "Did the file change since I
    read it?" is decided from device + inode only
    ([planning/notes/src/jobs.rs:11](crates/planning/notes/src/jobs.rs#L11),
    [planning/contacts/src/jobs.rs:83](crates/planning/contacts/src/jobs.rs#L83)), so an editor
    that rewrites in place is not noticed and its edit is overwritten. Notes publishes the
    destination ([notes/src/jobs.rs:214](crates/planning/notes/src/jobs.rs#L214)) before checking
    the source ([:222](crates/planning/notes/src/jobs.rs#L222)). Calendar
    ([planning/calendar/src/jobs.rs:74](crates/planning/calendar/src/jobs.rs#L74)) and todo-list
    ([planning/todo-list/src/jobs.rs:127](crates/planning/todo-list/src/jobs.rs#L127)) store no
    identity at all. Add size/mtime/ctime to the identity, check before publishing, and refuse
    the rename on mismatch.
31. **A pending journal that can't be finished wedges the crate for good.** (Done 2026-12-16 for every crate
    listed: a journal that cannot be decoded or conflicts is logged red and moves to
    `.pending.failed-<ms>`, I/O errors keep it, and temp cleanup keeps the files a failed journal
    names. The same quarantine code is now copied in 8 crates; item 62 can move it to au-core.) Every run replays
    `.pending` first and stops on its error, so one crash at the wrong moment fails every later
    job until someone deletes the file by hand:
    [notes/src/jobs.rs:315](crates/planning/notes/src/jobs.rs#L315),
    [contacts/src/jobs.rs:178](crates/planning/contacts/src/jobs.rs#L178) (its tests codify it),
    [media-converter/src/jobs.rs:230](crates/media/media-converter/src/jobs.rs#L230),
    [document-converter/src/jobs.rs:110](crates/text/document-converter/src/jobs.rs#L110),
    [playback-log/src/store.rs:58](crates/media/playback-log/src/store.rs#L58),
    [compression/src/jobs.rs:51](crates/files/compression/src/jobs.rs#L51),
    [encrypter/src/jobs.rs:111](crates/files/encrypter/src/jobs.rs#L111),
    [downloader/src/files.rs:266](crates/network/downloader/src/files.rs#L266) (called at
    [downloader/src/lib.rs:139](crates/network/downloader/src/lib.rs#L139)). On an unrecoverable
    journal: log red, move it to `.pending.failed`, carry on; test that path.
32. **Stopped jobs are recorded as done.** A stopped, partial run is saved as the job's reply
    ([files/file-mover/src/jobs.rs:156](crates/files/file-mover/src/jobs.rs#L156),
    [mail/attachment-saver/src/lib.rs:195](crates/mail/attachment-saver/src/lib.rs#L195)).
    Record "stopped" apart from "done". See item 88 for crash recovery.
33. **A job id's saved reply is returned for a different request.** Records keep only the
    reply, keyed by job id: [bulk-renamer/src/lib.rs:162](crates/files/bulk-renamer/src/lib.rs#L162),
    [compression/src/lib.rs:163](crates/files/compression/src/lib.rs#L163),
    [encrypter/src/lib.rs:113](crates/files/encrypter/src/lib.rs#L113). Store a request hash and
    refuse a mismatch. See item 71 for repeats of completed jobs. Use fixed-length hashed keys
    for [compression](crates/files/compression/src/jobs.rs#L47).
    Syncer saves and checks the request and uses a fixed-length hashed record name.
34. **Decompression bombs.** (Done 2026-12-16: text-extractor members stop at 64 MiB, and EPUB
    fails when its text passes 64 MiB. compression reads each zip member to at most its header size,
    and unpack stops below `min_free_mib` free (default 5120) and publishes nothing.)
    Still open, low: the 7z decoder reserves the dictionary size from the archive header
    (`sevenz-rust2` 0.21.6, `src/decoder.rs:102`). The crate has no public memory limit
    (`MAX_MEM_LIMIT_KB` is a private constant, `src/reader.rs:18`) and `Coder::properties` is
    `pub(crate)`, so the size cannot be read first. Both LZMA and LZMA2 dictionaries top out near
    4 GiB. Pages are used only as data is decoded (inferred from Linux overcommit; not tested).
    Options: ask upstream to expose a limit, or parse the 7z header ourselves.
35. **log-reader reads the whole journal and every log before filtering.** (Done 2026-12-16: journalctl and
    dmesg get `--since/--until=@SECONDS`, lines are filtered while parsed, old files are skipped by
    mtime, lines are capped at 1 MiB, and at most 100,000 lines are kept with a "cut" issue.) `journalctl --all`
    with no time bounds ([system/log-reader/src/sources.rs:221](crates/system/log-reader/src/sources.rs#L221)),
    filtering only afterwards ([lib.rs:113](crates/system/log-reader/src/lib.rs#L113)), and an
    uncapped line buffer ([sources.rs:164](crates/system/log-reader/src/sources.rs#L164)).
    crash-reporter triggers this for a 35 s window
    ([system/crash-reporter/src/evidence.rs:14](crates/system/crash-reporter/src/evidence.rs#L14)).
    Pass `--since/--until` down, filter while parsing, cap lines and bytes.
36. **Other unbounded reads.** Whole files read with no cap:
    [mail-parser/src/lib.rs:116](crates/mail/mail-parser/src/lib.rs#L116) (and multipart nesting is
    uncapped, [:306](crates/mail/mail-parser/src/lib.rs#L306); every attachment is copied again
    into the reply, [:354](crates/mail/mail-parser/src/lib.rs#L354)),
    [calendar/src/lib.rs:228](crates/planning/calendar/src/lib.rs#L228),
    [contacts/src/lib.rs:246](crates/planning/contacts/src/lib.rs#L246),
    [todo-list/src/lib.rs:247](crates/planning/todo-list/src/lib.rs#L247),
    [notes/src/lib.rs:279](crates/planning/notes/src/lib.rs#L279) (notes `find` also keeps every
    match and never checks `stopping()`, [:262](crates/planning/notes/src/lib.rs#L262)),
    [clipboard_adapter.rs:29](crates/app/ava-utils/src/clipboard_adapter.rs#L29),
    [process_watchdog_adapter.rs:15](crates/app/ava-utils/src/process_watchdog_adapter.rs#L15).
    downloader has per-read timeouts but no size or total-time limit
    ([downloader/src/lib.rs:184](crates/network/downloader/src/lib.rs#L184)). hasher's cache never
    evicts a record ([files/hasher/src/lib.rs:198](crates/files/hasher/src/lib.rs#L198)). One capped,
    stop-checked read helper in au-core fixes most of these.
37. **External tools can hang a job forever.** Blocking `.output()` with no deadline, and
    `stopping()` is only checked between calls:
    [firmware-lister/src/lib.rs:191](crates/system/firmware-lister/src/lib.rs#L191),
    [update-checker/src/lib.rs:125](crates/system/update-checker/src/lib.rs#L125),
    [process-watchdog/src/crashes.rs:263](crates/system/process-watchdog/src/crashes.rs#L263),
    [network-sensor/src/watch.rs:42](crates/network/network-sensor/src/watch.rs#L42). Unbounded
    pipe reads: [clipboard/src/desktop.rs:173](crates/system/clipboard/src/desktop.rs#L173),
    [audio-control/src/pipewire.rs:224](crates/media/audio-control/src/pipewire.rs#L224),
    [ocr/src/engine.rs:64](crates/images/ocr/src/engine.rs#L64). Wait loops with no wall-clock
    deadline: [document-converter/src/tools.rs:206](crates/text/document-converter/src/tools.rs#L206),
    [loudness-meter/src/lib.rs:186](crates/media/loudness-meter/src/lib.rs#L186),
    [scene-splitter/src/tool.rs:116](crates/media/scene-splitter/src/tool.rs#L116),
    [media-converter/src/tool.rs:81](crates/media/media-converter/src/tool.rs#L81).
    system-sensor sleeps the whole CPU window, any u64, unstoppably
    ([system-sensor/src/lib.rs:88](crates/system/system-sensor/src/lib.rs#L88)). One shared
    spawn/wait/kill/cap helper in au-core. The role of `max_job_time` with the planned
    "still alive" signal is open (item 69).
38. **Clock records ticks as passed blindly.** (Done 2026-12-16: the store lock is released
    during emit. Kept: a clock set back waits until it catches up, so no tick repeats. Still open:
    `emit` returns nothing, so "passed" cannot tell a sent tick from a dropped one;
    `!ctx.stopping()` after emit would mark a tick sent just before a stop as failed.) A tick is recorded `passed: true` whether or not
    the emit got through
    ([system/clock/src/listener.rs:110](crates/system/clock/src/listener.rs#L110)), and the store lock is held across the emit
    ([:42](crates/system/clock/src/listener.rs#L42)–[:141](crates/system/clock/src/listener.rs#L141)),
    blocking add/remove/list. Also, when the system clock is set back, a schedule's last tick lies
    in the future and it sends nothing until the clock catches up
    ([:93](crates/system/clock/src/listener.rs#L93)); decide whether that is wanted.
    Once flows exist, make `list` show whether the job the tick started passed.
39. **Blocking file locks ignore `stopping()`.** (Done 2026-12-16: every job lock now polls `try_lock`
    every 100 ms and returns a stopped error when the job stops. This also covers 10 crates the
    list below missed: attachment-saver, audio-control, camera-capture, media-converter, calendar,
    contacts, todo-list, notes, playback-log and document-converter.) A hung peer makes queued jobs unstoppable:
    [file-mover/src/lib.rs:149](crates/files/file-mover/src/lib.rs#L149),
    [bulk-renamer/src/lib.rs:149](crates/files/bulk-renamer/src/lib.rs#L149),
    [compression/src/jobs.rs:38](crates/files/compression/src/jobs.rs#L38),
    [encrypter/src/jobs.rs:44](crates/files/encrypter/src/jobs.rs#L44),
    [duplicate-finder/src/lib.rs:121](crates/files/duplicate-finder/src/lib.rs#L121),
    [clipboard/src/jobs.rs:25](crates/system/clipboard/src/jobs.rs#L25),
    [clock/src/store.rs:68](crates/system/clock/src/store.rs#L68),
    [process-watchdog/src/lib.rs:180](crates/system/process-watchdog/src/lib.rs#L180),
    [crash-reporter/src/lib.rs:167](crates/system/crash-reporter/src/lib.rs#L167). Poll `try_lock`
    and check `stopping()`, as downloader already does
    ([downloader/src/files.rs:32](crates/network/downloader/src/files.rs#L32)).
    Syncer now checks `stopping()` while it waits for its job lock.

69. **Signal that work is still alive.** Each crate keeps its own signal going while it
    works or waits. The signal comes from the work itself. Connected neighbours notice
    and report when it stops. Warn only when it stops. Decide how this affects
    `max_job_time` and the yellow, orange and red times.
70. **Reset the crash cutoff.** After 5 crashes in 10 minutes, a job the user starts by hand
    lets the crate run again.
71. **Refuse repeats of completed jobs.** Report "already done".
88. **Recover saved jobs after a crash.** Never send the same job twice, even after a crash.
    The crate saves the job before it starts work. After a restart, only work that changes
    nothing visible may start again from the beginning. Keep proven checkpoints. Report
    unprovable outside actions as `outcome unknown`. If the crate crashed before it saved the
    job, tell the sender the job did not run once absence is confirmed.
    Keep the ID, request hash and outcome for the life of the crate's data. Expire large
    replies after `job_memory_days`.
    Do this with items 31, 32, 33 and 62.
    Ava approved the [plan](docs/never-sent-twice-plan.md) on 2026-12-14. Implementation pending.

## P0b — Medium and low bugs (from the 2026-12-09 reviews)

Fix after P0. Medium first.

40. **Network policy differs between crates.** downloader never sets `max_redirects(0)`
    ([network/downloader/src/lib.rs:184](crates/network/downloader/src/lib.rs#L184)), so a public
    URL can redirect to an intranet host or to plain HTTP; weather-fetcher disables neither
    redirects nor env proxies ([network/weather-fetcher/src/lib.rs:262](crates/network/weather-fetcher/src/lib.rs#L262))
    and accepts `http://` ([:100](crates/network/weather-fetcher/src/lib.rs#L100)). web-searcher and
    network-sensor do it right; use one policy.
41. **Runtime files.** `run/` and the sockets get umask permissions
    ([lib/au-core/src/locks.rs:83](crates/lib/au-core/src/locks.rs#L83),
    [serve.rs:53](crates/lib/au-core/src/serve.rs#L53)); with umask 002/000 other users can
    connect. Create `run/` 0700 and sockets 0600. The pid file is written in place and never
    removed ([serve.rs:46](crates/lib/au-core/src/serve.rs#L46)); the crash file is rewritten in
    place, so a crash mid-write loses the count
    ([locks.rs:295](crates/lib/au-core/src/locks.rs#L295)). `crash_note_text` can sleep up to 1 s
    while holding the restart lock ([locks.rs:336](crates/lib/au-core/src/locks.rs#L336)).
42. **Runtime limits.** Incomplete multi-part messages are never expired
    ([lib/au-core/src/frame.rs:318](crates/lib/au-core/src/frame.rs#L318)); one thread per
    connection and per job, no cap ([serve.rs:120](crates/lib/au-core/src/serve.rs#L120),
    [:216](crates/lib/au-core/src/serve.rs#L216)); a result file's size is checked, then the
    file is read (TOCTOU, [serve.rs:604](crates/lib/au-core/src/serve.rs#L604)). (Done
    2026-12-10: `size_limit` now has a 1 KiB minimum,
    [limits.rs](crates/lib/au-core/src/limits.rs).)
43. **A crate's startup error never reaches the user.** The child's stderr goes to /dev/null
    ([app/ava-utils/src/visitor.rs:110](crates/app/ava-utils/src/visitor.rs#L110)); a bad socket
    path or folder permission shows only as "timed out waiting for … to start".
44. **Every local build has build id `0.1.0`** unless `AU_BUILD_ID` is set
    ([lib/au-core/src/frame.rs:17](crates/lib/au-core/src/frame.rs#L17)), so "different builds
    refuse to talk" does not hold for ordinary builds. Embed a real build hash.
45. **Test hooks ship in the release binary.** The hidden `__crashtest` crate
    ([app/ava-utils/src/main.rs:195](crates/app/ava-utils/src/main.rs#L195)) and
    `AU_TEST_FAST_BACKOFF` ([lib/au-core/src/locks.rs:260](crates/lib/au-core/src/locks.rs#L260)).
    Gate both behind `cfg(test)` or a build flag.
46. **Atomic writes widen file permissions.** The temp file gets umask permissions and is
    renamed over the target, so a 0600 `.ics`/`.vcf` becomes 0644
    ([lib/cards/src/atomic.rs:34](crates/lib/cards/src/atomic.rs#L34)); its temp name has no pid,
    so two processes can collide ([atomic.rs:24](crates/lib/cards/src/atomic.rs#L24)). The GUI's
    config.toml save has the same mode problem, no fsync and an unlocked read-modify-write
    ([app/gui/src/settings.rs:83](crates/app/gui/src/settings.rs#L83)), and leaves its temp file
    behind when the rename fails; save errors go only to
    stderr ([app/gui/src/lib.rs:291](crates/app/gui/src/lib.rs#L291)), and an unparseable
    config.toml silently loads the defaults
    ([settings.rs:31](crates/app/gui/src/settings.rs#L31)).
47. **Partial lists returned as complete.** On stop these return Ok with no "stopped" flag:
    [process-lister/src/lib.rs:117](crates/system/process-lister/src/lib.rs#L117) (watchdog then
    records a partial reading), [bluetooth/src/lib.rs:145](crates/system/bluetooth/src/lib.rs#L145),
    [file-finder/src/lib.rs:266](crates/files/file-finder/src/lib.rs#L266),
    [recent-files/src/xbel.rs:23](crates/files/recent-files/src/xbel.rs#L23). disk-usage returns
    `stopped: true`; do the same.
48. **iCalendar times and recurrence.** Floating times (no TZID, no Z) are read as UTC, not local
    ([planning/calendar/src/ical.rs:88](crates/planning/calendar/src/ical.rs#L88),
    [planning/todo-list/src/calendar.rs:278](crates/planning/todo-list/src/calendar.rs#L278)), and
    RRULE/RDATE/EXDATE are never expanded ([ical.rs:93](crates/planning/calendar/src/ical.rs#L93)),
    so a weekly event that started before the window never shows, with no problem reported. The
    plan is to expand repeating events in calendar. Both crates will read times without a zone
    as local time.
49. **todo-list duplicate UIDs.** Duplicate UIDs only warn and edits hit the first
    ([todo-list/src/calendar.rs:91](crates/planning/todo-list/src/calendar.rs#L91)); contacts
    refuses ambiguous UIDs, do the same. (Done 2026-12-10: an empty `.ics` reads as an empty
    calendar, and todo-list and contacts drop a leading BOM when reading.)
50. **invoice-reader trusts the model's date.** The date is not checked against its quote, unlike
    amounts and sender ([money/invoice-reader/src/lib.rs:188](crates/money/invoice-reader/src/lib.rs#L188)).
    Needs a decision on which date formats to accept (03/04 is ambiguous). (Not a bug: `items`
    is required on purpose; a reply without it is "incomplete" and its test says so.)
51. **playback-log.** One corrupt entry fails every request, Delete included
    ([media/playback-log/src/lib.rs:191](crates/media/playback-log/src/lib.rs#L191),
    [store.rs:45](crates/media/playback-log/src/store.rs#L45)); a file that played to the end is
    offered as "resume here" ([views.rs:32](crates/media/playback-log/src/views.rs#L32)); player
    and playback-log each define the same `Action`/report types, joined only through JSON
    ([lib.rs:38](crates/media/playback-log/src/lib.rs#L38),
    [player/src/lib.rs:41](crates/media/player/src/lib.rs#L41)).
52. **process-watchdog.** A process that renames itself has its whole CPU time counted again
    ([system/process-watchdog/src/lib.rs:368](crates/system/process-watchdog/src/lib.rs#L368));
    retention truncates u128 to u64 ([:309](crates/system/process-watchdog/src/lib.rs#L309));
    any `core.*` file or folder with six dot parts parses as a systemd core
    ([crashes.rs:204](crates/system/process-watchdog/src/crashes.rs#L204)).
53. **duplicate-finder calls hasher and media-converter in-process**
    ([files/duplicate-finder/src/compare.rs:31](crates/files/duplicate-finder/src/compare.rs#L31))
    through a hand-made ctx with only ffmpeg/ffprobe: their other settings, job records and locks
    are bypassed. It is the only cross-crate in-process call. Route it normally, or move the
    shared code into a library crate.
54. **file-mover temp files.** Staged copies sit next to the destination
    ([files/file-mover/src/jobs.rs:291](crates/files/file-mover/src/jobs.rs#L291)), but cleanup
    scans only its own folders, so a crash leaves `.file-mover.tmp-*` in e.g. `~/Downloads`. In its
    data folder cleanup deletes any dotfile matching `.*.tmp-*` older than 1 h
    ([:477](crates/files/file-mover/src/jobs.rs#L477)); in trash only `.file-mover*` names. A
    corrupt job record is skipped with no log ([:438](crates/files/file-mover/src/jobs.rs#L438)).
55. **Check-then-rename races.** The target is checked free, then `rename` replaces whatever
    appeared: [network/downloader/src/files.rs:224](crates/network/downloader/src/files.rs#L224),
    [media/camera-capture/src/jobs.rs:162](crates/media/camera-capture/src/jobs.rs#L162). Use
    `RENAME_NOREPLACE` as document-converter does. downloader also accepts a body without
    Content-Length that ends early as complete
    ([transfer.rs:177](crates/network/downloader/src/transfer.rs#L177)).
56. **Done 2026-12-10 (`2e75541`).** secret-finder labelled `sk-ant-…` keys as OpenAI. It now uses
    the gitleaks rules, which have one rule per key type; its test covers Anthropic, OpenAI and
    Stripe keys.
57. **Low, files crates.** (Done 2026-12-10: git-reader reads the `untracked` setting only for
    `changes`.) trash-lister validates
    mountinfo even when `drives` is a list ([trash-lister/src/lib.rs:85](crates/files/trash-lister/src/lib.rs#L85));
    metadata-probe aborts the job if ExifTool can't start
    ([metadata-probe/src/lib.rs:116](crates/files/metadata-probe/src/lib.rs#L116)) and stops
    reading at its output cap ([exiftool.rs:53](crates/files/metadata-probe/src/exiftool.rs#L53));
    compression aborts the whole unpack on a duplicate entry name
    ([compression/src/formats.rs:90](crates/files/compression/src/formats.rs#L90)); encrypter's
    input open follows symlinks with no identity re-check
    ([encrypter/src/lib.rs:124](crates/files/encrypter/src/lib.rs#L124)); disk-usage never dedupes
    filesystems with `f_fsid == 0` ([disk-usage/src/mounts.rs:78](crates/files/disk-usage/src/mounts.rs#L78));
    bulk-renamer's check for a free staged name misses a broken symlink
    ([bulk-renamer/src/jobs.rs:342](crates/files/bulk-renamer/src/jobs.rs#L342)), unlikely to matter
    because the name has the pid and a counter.
58. **Low, other crates.** (Done 2026-12-10: keyword-extractor reads the model settings only
    when the model is used; document-converter refuses an output folder inside its jobs folder;
    notes treats renaming to the same title as a body change.)
    barcode-reader can't be stopped mid-decode and allows 16384² images
    ([images/barcode-reader/src/lib.rs:77](crates/images/barcode-reader/src/lib.rs#L77));
    `cards` accepts an END whose name doesn't match its BEGIN
    ([lib/cards/src/component.rs:95](crates/lib/cards/src/component.rs#L95)); a non-UTF-8 install
    path breaks job records in calendar ([jobs.rs:121](crates/planning/calendar/src/jobs.rs#L121)),
    todo-list ([jobs.rs:70](crates/planning/todo-list/src/jobs.rs#L70)) and attachment-saver
    ([lib.rs:36](crates/mail/attachment-saver/src/lib.rs#L36)); todo-list, contacts and the
    converters accept `..` and absolute paths in config, calendar refuses only `..`
    ([todo-list/src/lib.rs:174](crates/planning/todo-list/src/lib.rs#L174)); the speed test's 5 s
    body timeout against a 10 MB download fails slow links if ureq's timeout is a total budget
    ([network/network-sensor/src/speed.rs:29](crates/network/network-sensor/src/speed.rs#L29));
    media-converter stops reading a tool's output at 4 MiB without saying so
    ([media-converter/src/tool.rs:51](crates/media/media-converter/src/tool.rs#L51)): report "output
    too large" instead of whatever error the cut-off tool gives.
59. **Low, system crates.** The NM, udev and BlueZ watchers end with an error instead of
    reconnecting when the service restarts
    ([network-sensor/src/watch.rs:227](crates/network/network-sensor/src/watch.rs#L227),
    [usb-watcher/src/monitor.rs:50](crates/system/usb-watcher/src/monitor.rs#L50),
    [bluetooth/src/lib.rs:198](crates/system/bluetooth/src/lib.rs#L198)); firmware-lister reads
    exit code 2 as "no devices" for every query
    ([firmware-lister/src/lib.rs:197](crates/system/firmware-lister/src/lib.rs#L197));
    crash-reporter never prunes reports ([crash-reporter/src/lib.rs:182](crates/system/crash-reporter/src/lib.rs#L182)).
    (Not a bug: clock checks `time_zone` for every command on purpose, its test says so; the
    unreachable `Listen` arm is needed for the match.)
60. **Low, GUI.** The log view reads only the current 64 KiB tail
    ([app/gui/src/logs.rs:63](crates/app/gui/src/logs.rs#L63), as docs/gui.md says) and caches by
    length + mtime ([:68](crates/app/gui/src/logs.rs#L68)); `build.rs` doesn't watch `crates/`
    itself, so a new group folder needs a clean build
    ([app/gui/build.rs:16](crates/app/gui/build.rs#L16)); the starter thread has no
    `catch_unwind`, so a panic would skip the remaining crates
    ([lib.rs:578](crates/app/gui/src/lib.rs#L578)).
61. **Adapters flatten errors to strings** (`map_err(|e| e.to_string())`, e.g.
    [notes_adapter.rs:45](crates/app/ava-utils/src/notes_adapter.rs#L45)), losing the source chain.
    Fold into item 26.
62. **Shared helpers: one fix for many items above.** The rule "move the shared part into a
    library crate" is broken by: job records reimplemented in 15 crates with different formats,
    id checks and recovery (e.g. [notes/src/jobs.rs:57](crates/planning/notes/src/jobs.rs#L57));
    temp naming and cleanup copied with drifted predicates (au-core owns the convention at
    [lib/au-core/src/link.rs:54](crates/lib/au-core/src/link.rs#L54) but exports no helper; e.g.
    [disk-usage/src/lib.rs:174](crates/files/disk-usage/src/lib.rs#L174)); six atomic-write copies
    with different fsync guarantees ([cards/src/atomic.rs](crates/lib/cards/src/atomic.rs),
    [syncer/src/lib.rs:802](crates/files/syncer/src/lib.rs#L802),
    [bulk-renamer/src/jobs.rs:28](crates/files/bulk-renamer/src/jobs.rs#L28),
    [file-mover/src/jobs.rs:411](crates/files/file-mover/src/jobs.rs#L411),
    [compression/src/jobs.rs:258](crates/files/compression/src/jobs.rs#L258),
    [encrypter/src/jobs.rs:162](crates/files/encrypter/src/jobs.rs#L162)); mountinfo escapes decoded
    twice ([trash-lister/src/lib.rs:290](crates/files/trash-lister/src/lib.rs#L290),
    [disk-usage/src/mounts.rs:45](crates/files/disk-usage/src/mounts.rs#L45)). Doing job records,
    temps, atomic write, capped reads (36) and child processes (37) in au-core first fixes most
    of 31–37 and 46 in one pattern.

72. **Done 2026-12-14.** Log lines use local time with milliseconds. The GUI and crash-reporter also read older lines.
73. **Add a stop signal to `ctx` that a crate can sleep on.**
74. **Done 2026-12-14.** git-reader groups summaries by local day across clock changes.
75. **Done 2026-12-14.** `clipboard set image <file>` detects the media type from the file and refuses unsupported images.

## P1 — Docs that lie or contradict themselves

**The docs rewrite (decided 2026-12-05):** rewrite the project docs (README, docs/*, openquestions) and the 51 built crates' READMEs, one doc at a time
with Ava. Goal: every claim matches the code, and the docs are restructured (one place per
topic, shorter files); rules keep their meaning. **Project docs done 2026-12-05:** the rules
moved from architecture.md to rules.md; architecture.md says per section what is built today;
crates.md is generated from crate-list.md. Left: the 51 built crates' READMEs.

11. **Done 2026-12-05.** README rewritten: no false claims, quick start that runs the program, next steps, every doc linked.
12. **Done 2026-12-14.** Ava settled visitor restarts, feedback and stop versus disable.
    See [Rules](docs/rules.md) and [Architecture](docs/architecture.md).
13. **Done 2026-12-05.** The crate list is now `docs/crate-list.md` (edited by hand), and
    `docs/crates.md` is generated from it by `just crates` (tier-check `--write`). A tier-check
    test fails if crates.md is out of date. Generating from the manifests instead is still open:
    only built crates have one.
14. **Done 2026-12-05.** architecture.md now says the install check is not built yet (each section ends with what is
    built today). Building the check is still worth doing; it is item 26's drift guard.
15. **Done 2026-12-05.** roadmap.md rewritten: built, not built yet (37 crates, the runtime pieces, the GUI's step 5),
    later. The order to work in lives here in TODO.md.
16. **Done 2026-12-05.** Delete or commit `audit.md`: its findings not already here became items 6 (test cleanup), 9 and 10; the file is deleted.
63. **Project docs that still claim too much** (found 2026-12-09).
    - [Declarations](docs/architecture.md#declarations) describes `run(request, ctx)`; the
      adapter trait takes and returns JSON ([adapter.rs:20](crates/lib/au-core/src/adapter.rs#L20)).
      [:19](docs/architecture.md#L19) lists `settings` as a manifest field, but barcode-reader,
      mail-parser and secret-finder have none.
    - The window says "Stopped: starts when a job needs it"
      ([app.slint:581](crates/app/gui/ui/app.slint#L581)), but the GUI starts every crate when it opens.
    - [README.md:12](README.md#L12): the quick start runs from `target/release`, where data sits
      next to the program and `cargo clean` deletes it. Add one line: for trying only.
64. **Crate READMEs and manifests that don't match the code** (do with the README rewrite).
    - Done 2026-12-14. Removed the undo promise and documented permanent deletion in the
      [file-mover README](crates/files/file-mover/README.md).
    - [encrypter/README.md:9](crates/files/encrypter/README.md#L9) offers keyring keys; only typed
      passphrases exist ([encrypter_adapter.rs:59](crates/app/ava-utils/src/encrypter_adapter.rs#L59)).
    - [usb-watcher/README.md:8](crates/system/usb-watcher/README.md#L8) names udisks; the code
      uses only udevadm, sysfs and mountinfo.
    - [cards/README.md:5](crates/lib/cards/README.md#L5) says three crates use it; metadata-probe
      is a fourth ([Cargo.toml:10](crates/files/metadata-probe/Cargo.toml#L10)).
    - [media-converter/README.md:12](crates/media/media-converter/README.md#L12) expects
      loudness-meter and a subtitle file "handed in by the wiring", but neither loudness-meter nor
      subtitle-sync is in the manifest's `uses`
      ([manifest.toml:3](crates/media/media-converter/manifest.toml#L3)), so no flow could carry
      their results.
    - `uses` that the code never exercises:
      [update-checker/manifest.toml:4](crates/system/update-checker/manifest.toml#L4)
      (package-lister), [process-watchdog/manifest.toml:4](crates/system/process-watchdog/manifest.toml#L4)
      (system-sensor). Wire them or drop them.
    - 18 command helps lack the `: usage` text the GUI's hint reads (e.g.
      [clock/manifest.toml:19](crates/system/clock/manifest.toml#L19)); four settings defaults
      are integers where the rest are strings (e.g.
      [camera-capture/manifest.toml:29](crates/media/camera-capture/manifest.toml#L29)).
    - Setting defaults are written again in the code (e.g.
      [notes/src/lib.rs:123](crates/planning/notes/src/lib.rs#L123)), and nothing checks that they
      match the manifest. Fold into item 14's install check.
65. **Needs a primary-source check** (the reviews could not settle these from the repo):
    - Slint licence: [design-decisions.md:21](docs/design-decisions.md#L21) says royalty-free;
      [gui/Cargo.toml:10](crates/app/gui/Cargo.toml#L10) doesn't record which terms apply.
    - ureq's `timeout_recv_body`: total budget or per read? (item 58, speed test).
    - fwupdmgr/dnf/flatpak exit code 2: "nothing found" or a real error? (item 59).
    - Minimum Rust version: `File::lock` ([file-mover/src/lib.rs:149](crates/files/file-mover/src/lib.rs#L149))
      needs a recent std; there is no `rust-version` or `rust-toolchain` file.

## P2 — Housekeeping (an afternoon)

17. **Done 2026-12-05.** Prune the `.claude/` graveyard: the 15 `agent-*` worktrees, `codex-camera-capture` (merged) and `merge-station` are removed with their branches; worktrees pruned. The Codex merge script already removes a crate's worktree after merging it. Also deleted the Slint/fenestra test apps. `.claude/` went from ~62 GB to 6 MB.
18. **Done 2026-12-05.** Delete the 8 core dumps: the 8 ava-utils dumps from 2026-12-03 are deleted. Other programs' dumps were left alone.
19. **Done 2026-12-05.** `.gitignore`: `.claude/worktrees/` and `.claude/agents-kit/` are ignored in `.gitignore` (agents-kit was only in the local `.git/info/exclude`); `tools/tier-check/target` is ignored by `target`.
20. **Done 2026-12-05.** Example `config.toml` in docs/configuration.md, with the real keys (`size_limit`, `disk_size`,
    crate sections, `[gui]`) and which general settings are built.
21. **Done 2026-12-05.** Repo hygiene: `git status` is clean. CHANGELOG.md and CONTRIBUTING.md are
    deleted (no releases; `git log` is the history); the git rules moved to `docs/development.md`.
    (A new CONTRIBUTING.md, about the licence, was added in `17c4d24`.)
    `tiers.md` became `docs/crate-list.md` + the generated `docs/crates.md` (item 13).
66. **`just` and tier-check gaps** (found 2026-12-09).
    - **Done 2026-12-10.** `just install` ([justfile](justfile)) builds `ava-utils` into
      `~/.local/share/ava-utils/` and links `ava-utils` and `au` (if that name is free) in
      `~/.local/bin`. The stale `target/release/au` from Nov 16 is still there; delete it.
    - **Done 2026-12-10.** `just fmt/clippy/check` now cover tier-check too. Still: there is no
      CI, so nothing runs unless someone runs `just`.
    - tier-check ignores a malformed bullet (it can vanish from crates.md), accepts duplicate
      `uses`, and `--write` with no value silently does nothing
      ([tools/tier-check/src/parse.rs:64](tools/tier-check/src/parse.rs#L64),
      [main.rs:19](tools/tier-check/src/main.rs#L19)); it marks only one path of a cycle, so other
      members get extra tier errors ([check.rs:116](tools/tier-check/src/check.rs#L116)).
      The checker excludes declared feedback arrows from tier checks and refuses cycles
      among ordinary uses. The runtime still needs to send feedback (item 76).
    - **Done 2026-12-14.** `just crate-map` generates the git-ignored `crate-map.html` from
      the current list, including multi-digit tiers. `just crate-map-check` detects a stale
      copy.
67. **Benchmarks** (found 2026-12-09).
    - **Done 2026-12-10:** `ipc run` refuses to run in a folder with `Cargo.toml` or `.git`
      (it deletes `inbox`, `log` and the sockets where it runs); `run_all.sh` stops on a failed
      build, puts `msgsize_max` back on any exit, and ends with DONE WITH FAILURES when a method
      failed.
    - **Done 2026-12-14.** [ipc-summary](benchmarks/ipc/src/bin/ipc-summary.rs) uses nearest-rank
      p99 (the 99th of 100 or 990th of 1,000) and reads all sizes in both saved CSVs.
    - The main tables ran without the required machine check
      ([RESULTS.md:5](benchmarks/ipc/RESULTS.md#L5)). `run_all.sh` deletes the previous results
      before it starts ([run_all.sh:10](benchmarks/ipc/run_all.sh#L10)).
    - process-vs-thread clones 1 MiB per trip on the channel side but reuses the socket buffer
      ([main.rs:100](benchmarks/process-vs-thread/src/main.rs#L100)); its statically linked block
      ([RESULTS.md:41](benchmarks/process-vs-thread/RESULTS.md#L41)) records no link flags.
68. **Test gaps** (found 2026-12-09, added 2026-12-14). Write each with the fix it belongs to.
    - No test for: `cards` keeping a file's permissions, or two writers at once (46); `run/` and
      socket permissions (41); tier-check's parse errors and `--write` (66).
    - The parsers for NetworkManager, udev, fwupd, UDisks, dnf/flatpak and journalctl are tested on
      made-up text only. Capture real output once per tool, so a format change is noticed.
    - Few tests for their size: encrypter (6), bluetooth (7), package-lister (7).

## P3 — Scope: freeze and converge

22. **Freeze tiers.md ambition.** Don't build tier 1+ crates beyond what's planned near-term.
    Mark the roadmap "Now" list as the only active scope.
23. **Archive README-only crate folders** (`crates/money/`, the placeholder READMEs in
    `media/`, `images/`, `text/`, `planning/`) into a `plans/` folder or a branch, so the tree
    only contains code that exists. READMEs for unbuilt crates are a to-do list wearing a
    crate's clothes. 37 folders today. The Codex scripts (`run-codex.sh`, `prep-codex.sh` in
    `.claude/agents-kit/`) look for a crate's spec in `crates/*/<name>/`, so update them in the
    same change.
24. **Answer the last [open question](openquestions.md).** Move the answer into its doc and
    remove the entry.
25. **Defer (explicitly, in roadmap.md):** flows, MCP server,_device pairing, GUI polish
    beyond current state, `au log`, tab completion. Write down "not now" so they stop
    re-growing in your head.

76. **Send declared feedback.** Push the value as soon as it changes. Feedback is one-way
    and never waits. Records still trigger nothing.
77. **Add manual stop, enable and disable.** A crate stopped by hand stays stopped until a job
    needs it. Opening the GUI skips it. A disabled crate stays off until enabled.
78. **Approve flows.** One approval covers every run. For a permanent delete, show exactly
    what will be deleted and make sure the user is certain. Where a phone asks is open.
    For power actions, flow approval counts as the yes. See item 82 for the run warning.
79. **Connect crates and set up flow branches.** Hello starts a neighbour that is not running.
    It skips neighbours that are disabled or stopped by hand. In a flow the sending crate
    opens the connection. Flag overlapping branch checks during setup. Let the user decide
    what happens, including in if/else chains.
80. **Keep live streams running.** A live stream is one long job and blocks auto-eject.
81. **Add browser OAuth for mail.** Keep the login in the system keyring.
82. **Build power-control with confirmation and a delay.** An approved flow does not ask
    again. Every power action shows the 10 second visible warning. Follow the
    [power-control rules](crates/system/power-control/README.md).

## P4 — Nice to have, only after P0–P3

26. Reduce adapter boilerplate: 52 near-identical `*_adapter.rs` files could be macro- or
    codegen-generated from `manifest.toml` (which also helps item 14).
27. `PROCESS_LISTER`/``static`` ordering in `main.rs` is arbitrary; sort `CRATES` alphabetically
    and generate it from the same source as the adapters. (Still true: `UPDATE_CHECKER` is
    declared after the `CRATES` list that uses it,
    [app/ava-utils/src/main.rs:192](crates/app/ava-utils/src/main.rs#L192).)
28. Consider workspace-level lints (`cargo misc-lints` or clippy config in Cargo.toml) so
    GUI-style `.expect()`/`unwrap_or_default` swallow patterns get caught in review. (Still
    none: no `[workspace.lints]` in [Cargo.toml](Cargo.toml) or any member.)

83. **Use binary messages by default.** Add a setting to turn them off. Fall back to JSON
    if binary fails or cannot be loaded. Choose the binary format when building this.
84. **Add a web-searcher provider setting.** Keep SearXNG as the default. Offer a paid API.
    Allow more providers to be added.
85. **Done 2026-12-14.** `mute` controls speakers. `mic-mute` controls the active input.
    Set `allow_volume_boost = true` to raise the limit to 150%. The default limit is 100%.
86. **Done 2026-12-14.** `contacts list` and `contacts find ""` list all contacts.
87. **Give GUI arguments separate fields.** First make manifests describe their arguments.
89. **A skeleton crate to copy.** Do this after item 26, so the skeleton does not copy the adapter
    boilerplate that item 26 removes. Add a skeleton crate with `Request`, `Response`, `Error`,
    `run`, a `TestCtx` test, a manifest and a README. Keep it a workspace member so `just test`
    builds it. Add `just new-crate GROUP NAME` to copy and rename it. Point
    `.claude/agents-kit/codex-template.md` at it instead of `crates/planning/notes`. Check first
    whether `just crates` accepts a crate that is not in `crate-list.md`.

## Suggested order of attack

1. ~~P2 housekeeping first~~ Done 2026-12-05.
2. P1 docs rewrite, step by step with Ava (started 2026-12-05).
3. ~~P0 items 1–2 (safety)~~ Done 2026-12-14. Continue with the rest of P0.
   Consider item 62 (shared helpers in au-core) before 31–37: it fixes most of them in one pattern.
4. P0b, medium items first.
5. Resolve the two remaining questions in item 24.
