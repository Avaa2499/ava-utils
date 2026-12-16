# Architecture

How ava-utils runs: how crates declare themselves, start, talk, log and are wired together. The rules it carries out are in [rules.md](rules.md); settings and their defaults in [configuration.md](configuration.md); the reasons behind the bigger choices in [design-decisions.md](design-decisions.md).

Each section ends with what is built today. Everything else in it is the plan.

## Declarations

- Each crate declares itself in a `manifest.toml` in its own folder. Template: `crates/lib/au-core/manifest-example.toml`.
- A manifest holds:
  - `name` and `description` (the description is the crate's "in → out" line in [crates.md](crates.md))
  - `uses`: the crates it takes from. Its tier is worked out from this, never written by hand.
  - `takes` and `gives`: what kind of data goes in and comes out
  - `output`: `one` result per job, or `over-time` results
  - `listener`: true or false (listeners are never auto-ejected)
  - `max_job_time` (optional): declared in some manifests. Its role is open.
  - `commands`: name and help text for `au help` and tab completion. Commands that need a yes have `permanent = true`.
  - `feedback`: its declared feedback arrows
  - `settings`: each setting with its default
- Install checks each manifest against its crate's code, so the two can't drift apart.
- Every crate has the same shape: a `Request` (one variant per command in its manifest), a `Response`, an `Error`, and one door, `run(request, ctx)`. Errors are sent back as messages and never crash the crate.
- `ctx` comes from the helper library and is all a crate sees of the outside: `progress()` for "still working", its settings (config and flow values), its log, its own data folder, `emit()` for crates that give results over time, `stopping()`, which tells a long-running crate to return, and `job_id()`, the job's ID. A crate never knows whether it runs as a process or a thread. A stop signal that a crate can sleep on is planned.
- All settings live in one `config.toml` next to the program file: a general section, then one `[crate-name]` section per crate. A missing value uses the default from the manifest (or [configuration.md](configuration.md) for general settings).
- Each crate has its own folder next to the program file, named after the crate (e.g. `calendar/`). It holds everything the crate makes: its data and its `logs/`. Only that crate writes in it. A setting may point a crate's data elsewhere (e.g. downloader's `folder`).

**Built today:** manifests, the crate shape and all of `ctx` for every built crate; `config.toml` is read for the general settings and each crate's section; each crate's own folder. **Not built yet:** the stop signal and the install check of manifest against code (the tier rules are checked on [crate-list.md](crate-list.md) by `just crates` instead); `max_job_time` is declared in some manifests but nothing enforces it; no manifest declares `feedback` yet.

## Running

- Nothing starts on its own. The user runs `au` (the name is set in the config file) to manage and talk to crates. Planned management commands are `list`, `status`, `enable`, `disable`, `check` and `help`. A crate job uses `au <crate> <args>`. The crate management plan drops the `install` and `remove` commands.
- `au` is a visitor, not a crate: it says hello as "au", sends its command, waits for "done", prints the reply and exits. It sits outside the tiers, like the user. If the crate is stopped, the visitor starts it with the two locks. The visitor restarts a crate that crashes mid-job. If `au` is stopped early, the crate finishes or drops the job and logs that nobody was waiting.
- Starting at login is a setting, off by default. When it is on, crates start at login subject to the manual stop and disable rules below. Today the GUI starts every crate when it opens. The plan is for it to skip crates that are disabled or stopped by hand.
- A running crate with nothing to do stays running, waiting on its socket (no CPU). There is no sleep mode. Closing the GUI never stops crates.
- Auto-eject (a setting, on by default): a crate unused for 2 hours (a setting) exits, and is started again when needed.
  - Listeners (crates that wait for something outside, like clock, file-watcher or hotkey-listener) are never ejected.
  - A crate is never ejected while it holds a message that isn't "done" or is in the middle of a job. A live stream is one long job and blocks auto-eject.
  - It sends "goodbye" to its neighbours before exiting, so they don't treat it as a crash.
- Planned: a crate stopped by hand stays stopped until a job needs it. A disabled crate stays off until enabled. A crate that needs it reports that it is disabled.
- A crate that needs another crate that isn't running (and isn't disabled) starts it, using the two locks below, so two crates never start the same crate twice.
- systemd is never required. A crate may use it when present, as a second source for extra reliability, but works the same with or without it.
- 64-bit only: x86_64 and aarch64. Times and file sizes are always 64-bit in files and messages. A time is milliseconds since the Unix epoch (1970-01-01 UTC).
- Each crate runs in its own process. A crash, a memory blow-up or a stuck crate stays inside that crate.
- Crate code never assumes it is a process, so another way of running (e.g. threads on Android) can be added later without changing crates.
- All crates are built into one program file, `ava-utils` (`au` for short). Crates built together always share the same helper library and message format.
- Tests cover every crate on its own and every possible chain of crates, so nothing that worked can break unnoticed.
- Crates talk directly over local socket files (Unix domain sockets), one per crate. The socket, locks, PID and crash files live in `run/` in each crate's folder. A socket path over 107 bytes is refused.
- On start, a crate makes its socket file, then says hello to the crates it uses and to the crates that use it. In the plan, hello starts a neighbour that is not running. It skips neighbours that are disabled or stopped by hand.
- The crate that uses the other opens the connection for calls outside flows. In a flow, the sending crate opens the connection. There is one connection per pair.
- Data is pushed to the receiver when it is ready. Nothing polls.
- Keep until done: the sender keeps each message in memory until the receiver says "done". When 1000 messages wait for "done", the sender waits before it sends more. The receiver replies "received" at once. Today it sends "still working" only after progress. The warning times are yellow at 11 seconds, orange at 21 seconds and red at 31 seconds. Visitors skip those warnings for listener commands that give results over time.
- Each crate keeps its own "still alive" signal going while it works or waits. The signal comes from the work itself so a frozen job cannot keep sending it. Connected neighbours notice and report when the signal stops. Warn only when it stops, however long the job takes. What this means for `max_job_time` and for the yellow, orange and red times is open.
- A crashed crate is restarted after a wait that doubles each time it crashes again: 1, 2, 4, then 8 seconds.
- Today the visitor sees the connection drop and restarts the crashed crate. Later a connected crate can do the same. Each crate has two OS file locks. The kernel lets only one process hold each lock:
  - the alive lock, held by the running crate itself
  - the restart lock, held by whoever is starting it
- To start or restart a crate:
  1. Try the restart lock. Taken: someone is already starting it. Stop.
  2. Got it: try the alive lock. Taken: the crate is alive. Let go and stop.
  3. Alive lock free: the crate is dead. Let go of the alive lock, start the crate, and wait until the new crate holds its alive lock.
  4. Only then let go of the restart lock.
- The crash count and times are kept in a small file next to the locks, changed only while holding the restart lock.
- If the connection drops and the crate still holds the alive lock, the visitor sends hello.
  A reply ends recovery. If there is no reply and the lock is still held, the visitor waits
  and checks again. A socket connection alone can succeed while the crate shuts down.
- Ctrl-C in the terminal, like Stop in the GUI, ends only the job being watched. The crate keeps running and takes the next job.
- After 5 crashes within 10 minutes, automatic restarts stop. A job the user starts by hand is planned to clear the cutoff and let the crate run again. Sending red to crash-reporter is also planned.

**Built today:** the program `ava-utils` with two front ends, `ava-utils <crate> <command> [arguments]` and `ava-utils gui`; each crate in its own process with its own socket and `run/` folder; starting with the two locks; keep until done with "received", "still working" (only after progress) and yellow/orange/red; the 1/2/4/8 s backoff, the crash file and the 5-in-10-minutes stop; "nobody was waiting". The visitor sends the job again after it restarts the crate. Tests cover each crate on its own and wired into the program. `just install` links `au` as a second name if it is free. **Not built yet:** `au`'s management commands; manual stop and disable; start at login; auto-eject; crate-to-crate connections and hello to neighbours (today only a visitor talks to a crate, so only the visitor restarts one); red going to crash-reporter (today red is only logged); the crash cutoff reset, "still alive" signal and stop signal; systemd as a second source; tests of chains, which need flows.

## Messages

- Today messages carry JSON. A job is `{job_id, request}`. A reply is `{"ok": ...}` or `{"error": "..."}`.
- For notes, contacts, calendar, todo-list and file-mover, terminal exit code `0` means a JSON reply on stdout. Check it for empty lists, data problems or skipped files. Exit code `2` means bad arguments or an unknown crate. Exit code `1` means a crate or runtime error, or no approval. An all-skipped file-mover job reports each path and reason as a crate error.
- Planned: binary messages by default, with a setting to turn them off. Fall back to JSON if binary fails or cannot be loaded. The binary format is open.
- Each message starts with its length (4 bytes), then its kind: hello, data, received, still working, done or goodbye.
- The sender numbers each data message. Each reply carries the number of the message it is for.
- Each data message says whether it holds bytes or a path.
- Size limit (a setting, 64 KiB by default): data up to the limit goes as bytes in one message.
- A result that is already a file goes as its absolute path. The sender does not change or delete it until "done". A file the sender did not make is never deleted.
- A result made in memory is kept in memory while the job runs. If it passes the disk size (a setting, 256 MiB by default), it is written to a file, and the rest of the result goes to that file.
- When the job is done: a result up to the size limit goes in one message; a bigger result in memory goes in 64 KiB pieces, which the receiver's helper library puts back together; a result on disk goes as its path.
- After "done", the sender frees the memory or deletes the temporary file it made to carry the result. These are only safety copies for delivery; a real result (e.g. a finished download) is never deleted by this.
- Temp files all use one naming pattern, `.<name>.tmp-<id>`. Each crate manages its own temp files, in its own folder. On start, a temp file it doesn't know is left from a crash: the crate checks its dates and decides what to do with it (resume, keep or delete).
- Every job carries an ID.
- The sender never sends the same job twice, even after a crash. The crate saves the job before it starts work. After a restart, the crate reads its own saved job and finishes it without repeating any work it already did. If the crate crashed before it saved the job, the sender is told that the job did not run.
- Refuse a repeat of a completed job as "already done".
- If the disk is too full for a file, the sender sends an error and does not crash.
- A crate that makes results over time (live captions, file changes) sends each result as its own message, as it is made. Each crate declares which kind of output it gives.
- Neither setting can go above 4 GiB, the most the 4-byte length allows.

**Built today:** JSON, message framing, chunking and result files. After a crash and restart, the visitor sends the job again with the same ID. Crates that remember completed IDs can return the saved reply. **Not built yet:** binary messages, recovery from the crate's saved job without a resend, refusal of completed job repeats and the disk-full check. Leftover temp files: the helper library deletes its own that are over an hour old on start; resuming or keeping one is up to each crate. Job IDs are remembered by each crate that changes something, in its own code.

Each CLI invocation makes a fresh job ID. The CLI has no option to supply one. [`job_memory_days`](configuration.md#crate-settings) sets how long notes, contacts, calendar, todo-list and file-mover keep completed write replies. File-mover checks that a repeated ID has the same request. It currently saves a stopped reply as completed. See [TODO items 32 and 33](../TODO.md).

## Upgrades

1. The new program file is renamed into place over the old one. Running crates keep running the old code.
2. Every running crate stops taking new jobs, finishes the job in hand, sends "goodbye" and exits. The time limit for finishing is a setting, 5 minutes by default. A job still running after that is stopped and lost.
3. The crates that were running before start again from the new file. Disabled crates stay off.
4. "hello" carries a build id. Crates from different builds refuse to talk to each other, so old and new never mix.

**Built today:** the build id in hello, and refusing a different build. **Not built yet:** steps 1–3.

## Logs

- Each crate writes its own log file, through the helper library. Only that crate writes to it.
- Log files live in a `logs` folder inside the crate's own folder (e.g. `calendar/logs/`). The program must be installed somewhere the user can write to (e.g. its own folder), never a system folder like `/usr/bin`.
- Each crate keeps its newest 15 MiB of log, in 15 pieces of 1 MiB. Lines are only ever added to the end. When a new piece starts, the oldest is deleted, so 14 to 15 MiB is always kept.
- When systemd is present, each line is also sent to journald as a second copy.
- Each line is plain text with the time, level, crate and message. The time is local, with three digits for milliseconds. Readers also accept older lines with whole seconds.
- Logs can be read as plain files, with `au log <crate>` (follow live, filter by level and time range; `au log` alone shows all crates merged by time), or in the GUI.
- The visitor that restarts a crate writes the crash time and, if known, how it died into the crash file. The restarted crate logs it in its own log on start. A panic also tries to log a last line itself.

**Built today:** per-crate log files, the 15 × 1 MiB rotation, the line format, the crash file and the panic's last line, and the GUI's Logs page. **Not built yet:** journald and `au log`.

## Wiring

- Output goes only along chains (flows) that have been defined, never automatically to every crate that could use it. A crate's `uses` limits which flows are allowed.
- A flow is a saved recipe (e.g. "when a new photo lands in ~/Photos, read its info, then tag it"). Each flow is its own TOML file in a `flows` folder next to the program file.
- A flow is carried out like a parcel with a route list. The first crate in a flow reads the flows that start with it, and sends its result with the remaining stops attached. Each crate does its part and its helper library passes the result to the next stop. No crate needs to know any other recipe, and there is no middleman. Changing a flow only affects new parcels; ones already on their way finish their old route.
- Each stop in a flow file can carry values for that crate, e.g. `folder = "~/Photos"` for file-watcher. They apply to that flow only and travel with the parcel; `config.toml` holds the defaults. Only settings the crate's manifest lists are allowed.
- A stop in a flow can branch with simple checks on the result, e.g. `if kind = "link"` → browser, `if kind = "contact"` → contacts. Setup flags overlapping checks. The user decides what happens where checks overlap, including in if/else chains. The helper library checks the branches at the hand-off. Checks can only look at fields the crate's manifest says it gives. A result that matches no check stops there and is logged; a flow can add an `else` stop to catch it.
- The AI reaches crates three ways: `au mcp` (an MCP server that shows groups, then crates and their commands, runs crate commands, and makes or changes flows), plain `au` commands in a shell, and flow files that Ava approves for more automated work. See [Trust](rules.md#trust) for flow approval.
- The GUI is a visitor outside the tiers, like `au`. It runs as `au gui` in the same program. Each button saves typing a command. It also has a drag-and-drop flowchart view for making flows. Its plan: [gui.md](gui.md).

**Built today:** the GUI's crate list, running commands and asking for a yes only for permanent deletes, and Logs. **Not built yet:** flows, flow settings in `ctx`, `au mcp` and the GUI's flowchart.
