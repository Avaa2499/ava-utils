# ava-utils

A toolbox of small modular Rust crates. Each crate does one job: data goes in, other data comes out. Durable and reliable first.

## Crates

- One job per crate. A crate is a black box, known only by what it takes and what it gives.
- A crate's answer depends only on what it is asked and how things are right now, never on who asked before. A sensor takes a fresh reading each time it is asked.
- Each piece of data has one owner: the crate that creates it. Other crates may read it, never keep their own copy.
- A crate's input comes from the user or another crate. Its output goes to the user or another crate.
- Never two crates doing the same job. A crate fed a different input is still the same crate.
- Keep crates small, but if two do mostly the same work, merge them or move the shared part into a library crate (shared code, not a tool).
- Library crates (shared code, not tools) live in `crates/lib/`. They have no manifest, no socket and no tier, and are not in tiers.md. The helper library is the library crate `au-core`.
- The planned crates, what each takes and gives, and what it uses are in [tiers.md](tiers.md). To see it as a map: `python3 tools/crate-map/gen.py tiers.md tools/crate-map/template.html crate-map.html`.

## Declarations

- Each crate declares itself in a `manifest.toml` in its own folder.
- A manifest holds:
  - `name` and `description` (the description is the "in → out" line in tiers.md)
  - `uses`: the crates it takes from. Its tier is worked out from this, never written by hand.
  - `takes` and `gives`: what kind of data goes in and comes out
  - `output`: `one` result per job, or `over-time` results
  - `listener`: true or false (listeners are never auto-ejected)
  - `max_job_time` (optional): only for work that can't report progress
  - `commands`: name and help text, for `au help` and tab completion
  - `feedback`: its declared feedback arrows
  - `settings`: each setting with its default
- `tiers.md` is generated from the manifests and never edited by hand.
- Install checks each manifest against its crate's code, so the two can't drift apart.
- Every crate has the same shape: a `Request` (one variant per command in its manifest), a `Response`, an `Error`, and one door, `run(request, ctx)`. Errors are sent back as messages and never crash the crate.
- `ctx` comes from the helper library and is all a crate sees of the outside: `progress()` for "still working", its settings (config and flow values), its log, its own data folder, `emit()` for crates that give results over time, and `stopping()`, which tells a long-running crate to return. A crate never knows whether it runs as a process or a thread.
- All settings live in one `config.toml` next to the program file: a general section, then one `[crate-name]` section per crate. A missing value uses the default from the manifest (or the README for general settings).
- Each crate has its own folder next to the program file, named after the crate (e.g. `calendar/`). It holds everything the crate makes: its data and its `logs/`. Only that crate writes in it. A setting may point a crate's data elsewhere (e.g. downloader's `folder`).

## Tiers

- Tier 0 crates need nothing but the user or the machine.
- Every other crate's tier is one below the deepest crate it uses. Arrows only point down.
- This makes circles impossible. Install checks it and refuses a crate whose tier is wrong.

## Circles

No circles by default. When one appears, fix it in this order:

1. A crate holds another crate's data: move the data to the crate that creates it.
2. Two crates do mostly the same work: merge them, or move the shared part into a library crate.

If none of these work, the loop is real feedback (the crate learns from its own results). Then it is allowed as a **feedback arrow**:

- explicitly declared, so every loop is visible
- one-way, never waits for an answer
- fires only when the value changed

Every circle must contain a feedback arrow. Install refuses an unmarked circle.

## Records

- What happened (plays, skips, searches) is kept as records.
- Each record type has one owner crate, which keeps it in its own file. Only the owner writes; anyone reads.
- Writing a record never triggers anything. A crate reads records when it runs. Feedback is therefore always a loop across time, never a spiral.
- Sources never read where crates write, and a crate ignores its own output.

## Running

- Nothing starts on its own. The user runs `au` (the name is set in the config file) to install, remove, list, start, stop and talk to crates, with the same commands as the old `au`: `install`, `remove`, `list`, `status`, `enable`, `disable`, `check`, `help`, and `au <crate> <args>`.
- `au` is a visitor, not a crate: it says hello as "au", sends its command, waits for "done", prints the reply and exits. It sits outside the tiers, like the user. If the crate isn't running, `au` starts it with the two locks (unless it is disabled). It never restarts crates. If `au` is stopped early, the crate finishes or drops the job and logs that nobody was waiting.
- Starting at login is a setting, off by default. When it is on, every crate starts at login, except disabled ones. The GUI also starts every crate except disabled ones.
- A running crate with nothing to do stays running, waiting on its socket (no CPU). There is no sleep mode; it stops only when disabled, at logout, or by auto-eject. Closing the GUI never stops crates.
- Auto-eject (a setting, on by default): a crate unused for 2 hours (a setting) exits, and is started again when needed.
  - Listeners (crates that wait for something outside, like clock, file-watcher or hotkey-listener) are never ejected. Each crate declares whether it is a listener.
  - A crate is never ejected while it holds a message that isn't "done" or is in the middle of a job.
  - It sends "goodbye" to its neighbours before exiting, so they don't treat it as a crash.
- Disabled means "don't run it right now". A disabled crate never starts on its own; a crate that needs it reports that it is disabled.
- A crate that needs another crate that isn't running (and isn't disabled) starts it, using the two locks below, so two crates never start the same crate twice.
- systemd is never required. A crate may use it when present, as a second source for extra reliability, but works the same with or without it.
- 64-bit only: x86_64 and aarch64. No 32-bit systems. Times and file sizes are always 64-bit in files and messages. A time is milliseconds since the Unix epoch (1970-01-01 UTC).
- Each crate runs in its own process. A crash, a memory blow-up or a stuck crate stays inside that crate.
- Crate code never assumes it is a process, so another way of running (e.g. threads on Android) can be added later without changing crates.
- All crates are built into one program file, `ava-utils` (`au` for short, the name set in the config file). Crates built together always share the same helper library and message format.
- Tests cover every crate on its own and every possible chain of crates, so nothing that worked can break unnoticed.
- Crates talk directly over local socket files (Unix domain sockets), one per crate. Windows uses the same sockets (Windows 10 April 2018 and later), through a separate crate until Rust's own Windows support is stable.
- On start, a crate makes its socket file, then says hello to the crates it uses and to the crates that use it.
- Between two crates, the crate that uses the other opens the connection. There is one connection per pair.
- Data is pushed to the receiver when it is ready. Nothing polls.
- Keep until done: the sender keeps each message in memory until the receiver says "done". The receiver replies "received" at once, then "still working" every 10 seconds until it is done. If "still working" is missed, the sender raises a warning at each step: yellow after 11 seconds and orange after 21 seconds (both only written to the sender's log), then red after 31 seconds, which is sent to crash-reporter as a declared feedback arrow (see [tiers.md](tiers.md)). If the receiver restarts, the sender sends the message again. This lives in the helper library, not in each crate.
- "Still working" means progress, not only that the process is alive: the helper library sends it only if the crate's own code reported progress since the last one (per file, per chunk, per percent). Work that can't report progress (one long external call) uses that tool's own progress output where it has one; otherwise the crate declares a maximum time per job, and going over it counts as red.
- A crashed crate is restarted after a wait that doubles each time it crashes again: 1, 2, 4, then 8 seconds.
- A crashed crate is restarted by a crate connected to it, which sees the connection drop. Each crate has two locks (OS file locks, so the kernel makes sure only one process holds each; the same on Linux and Windows):
  - the alive lock, held by the running crate itself
  - the restart lock, held by whoever is starting it
- To start or restart a crate:
  1. Try the restart lock. Taken: someone is already starting it. Stop.
  2. Got it: try the alive lock. Taken: the crate is alive. Let go and stop.
  3. Alive lock free: the crate is dead. Let go of the alive lock, start the crate, and wait until the new crate holds its alive lock.
  4. Only then let go of the restart lock.
- The crash count and times are kept in a small file next to the locks, changed only while holding the restart lock.
- If the connection dropped but the alive lock is still taken (Windows can free a dead process's lock late), try again after the next wait.
- After 5 crashes within 10 minutes, the crate is not restarted again, and red is sent to crash-reporter.

## Messages

- Each message starts with its length (4 bytes), then its kind: hello, data, received, still working, done or goodbye.
- The sender numbers each data message. Each reply carries the number of the message it is for.
- Each data message says whether it holds bytes or a path.
- Size limit (a setting, 64 KiB by default): data up to the limit goes as bytes in one message.
- A result that is already a file goes as its absolute path. The sender does not change or delete it until "done". A file the sender did not make is never deleted.
- A result made in memory is kept in memory while the job runs. If it passes the disk size (a setting, 256 MiB by default), it is written to a file, and the rest of the result goes to that file.
- When the job is done: a result up to the size limit goes in one message; a bigger result in memory goes in 64 KiB pieces, which the receiver's helper library puts back together; a result on disk goes as its path.
- After "done", the sender frees the memory or deletes its file.
- Temp files all use one naming pattern, `.<name>.tmp-<id>`. Each crate manages its own temp files, in its own folder. On start, a temp file it doesn't know is left from a crash: the crate checks its dates and decides what to do with it (resume, keep or delete).
- If the receiver crashes, the sender sends the result again from memory or from the file. If the sender crashes, it does the job again.
- If the disk is too full for a file, the sender sends an error and does not crash.
- A crate that makes results over time (live captions, file changes) sends each result as its own message, as it is made. Each crate declares which kind of output it gives.
- Neither setting can go above 4 GiB, the most the 4-byte length allows.

## Trust

- A crate can never pretend to be another crate.
- For now, every action a crate takes waits for Ava's yes, not only destructive ones. Later, only chosen actions will. The yes comes before the job is sent; without it, nothing is sent and nothing runs.

## Upgrades

1. The new program file is renamed into place over the old one. Running crates keep running the old code.
2. Every running crate stops taking new jobs, finishes the job in hand, sends "goodbye" and exits. The time limit for finishing is a setting, 5 minutes by default. A job still running after that is stopped and lost.
3. The crates that were running before start again from the new file. Disabled crates stay off.
4. "hello" carries a build id. Crates from different builds refuse to talk to each other, so old and new never mix.

## Logs

- Each crate writes its own log file, through the helper library. Only that crate writes to it.
- Log files live in a `logs` folder inside the crate's own folder (e.g. `calendar/logs/`). The program must be installed somewhere the user can write to (e.g. its own folder), never a system folder like `/usr/bin`.
- Each crate keeps its newest 15 MiB of log, in 15 pieces of 1 MiB. Lines are only ever added to the end. When a new piece starts, the oldest is deleted, so 14 to 15 MiB is always kept.
- When systemd is present, each line is also sent to journald as a second copy.
- Each line is plain text: time, level, crate, message, e.g. `2026-12-03 09:41:07 yellow media-converter: no progress for 11 s on message 42`.
- Logs can be read as plain files, with `au log <crate>` (follow live, filter by level and time range; `au log` alone shows all crates merged by time), or in the GUI.
- A crashing crate often can't log its own crash, so the neighbour that restarts it writes the crash (time, and how it died if the system says) into the crash file. The restarted crate logs it in its own log on start. A panic also tries to log a last line itself.

## Benchmarks

- Before running any benchmark, follow [benchmarks/README.md](benchmarks/README.md).

## Wiring

- Output goes only along chains (flows) that have been defined, never automatically to every crate that could use it. A crate's `uses` limits which flows are allowed.
- A flow is a saved recipe (e.g. "when a new photo lands in ~/Photos, read its info, then tag it"). Each flow is its own TOML file in a `flows` folder next to the program file.
- A flow is carried out like a parcel with a route list. The first crate in a flow reads the flows that start with it, and sends its result with the remaining stops attached. Each crate does its part and its helper library passes the result to the next stop. No crate needs to know any other recipe, and there is no middleman. Changing a flow only affects new parcels; ones already on their way finish their old route.

- Each stop in a flow file can carry values for that crate, e.g. `folder = "~/Photos"` for file-watcher. They apply to that flow only and travel with the parcel; `config.toml` holds the defaults. Only settings the crate's manifest lists are allowed.
- A stop in a flow can branch with simple checks on the result, e.g. `if kind = "link"` → browser, `if kind = "contact"` → contacts. The helper library checks them at the hand-off. Checks can only look at fields the crate's manifest says it gives. A result that matches no check stops there and is logged; a flow can add an `else` stop to catch it.
- The AI reaches crates three ways: `au mcp` (an MCP server that shows groups, then crates and their commands, runs crate commands, and makes or changes flows), plain `au` commands in a shell, and flow files that Ava approves for more automated work. Every action still waits for Ava's yes.
- The GUI is its own crate, but it is only a front end for `au`: each button saves typing a command. It also has a drag-and-drop flowchart view for making flows.

## Other devices

- Far in the future and put aside for a long while. The rules below only keep the door open.
- Each device runs its own ava-utils. A flow names a crate on another device as `device:crate` (e.g. `phone:notifier`); a plain name means this device. Device names are given when pairing. The helper library forwards anything with a device part.
- Devices trust each other by paired keys. Each device has its own key pair. Pairing shows a short code or QR on one device that the user confirms on the other. Only paired devices can connect, all traffic between them is encrypted, and a device can be unpaired at any time.
- Devices reach each other directly over a network they share: found on the home network, or by an address set in config. Away from home, a VPN the user runs works the same way.
- Relaying through other au devices, for when there is no direct path, will be a separate crate, left out for now. It is always disabled by default and is only ever turned on by the user explicitly, never by anyone or anything else (including the AI or a flow).

## Open

- Nothing open in the architecture right now.

## Git

- Commit after every small change, with a clear message. Never batch changes.
- **Push to `origin` after every commit.** Pull with rebase first; if a push is rejected, rebase and push again.
- Keep branches short-lived: merge to `main` quickly, then delete the branch.
