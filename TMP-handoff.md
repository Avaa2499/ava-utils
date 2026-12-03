# TMP handoff: cloud session to PC session

Written 2026-12-03 at the end of a cloud session. Branch: `claude/magical-meitner-d8bsqk` (draft PR https://github.com/Avaa2499/ava-utils/pull/1). Pull it first. Delete this file when you have read it.

## How Ava works

- Short answers in Simplified Technical English. Sentences can be about twice the STE length. Only what fits on a phone screen. One step at a time. No emojis.
- Never decide for her. Answer the question, give options, then stop. Give an opinion only when she asks, and label it.
- Verify everything. Cite sources. Label inferences. Write "WARNING: I cannot confirm this from my research" for anything unverified.
- Commit after every small change, push after every commit, pull with rebase first. Never batch.
- Never bring up the "post office" (broker) idea again.
- Benchmarks: follow `benchmarks/README.md`. All benchmarks so far ran on the cloud machine; `machine.txt` is that machine, so on the PC the spec check will differ. Report that to Ava and wait.

## Decided (all written in README.md)

- Running: one process per crate, one program file (`ava-utils <crate>`), socket files, hello steps, push not poll, keep until done.
- Warnings when "still working" is missed: yellow 11 s, orange 21 s (logged only), red 31 s (sent to crash-reporter as a feedback arrow).
- Restart wait 1, 2, 4, 8 s. After 5 crashes in 10 minutes: no more restarts, red to crash-reporter.
- Message format (README "Messages"): 4-byte length, kinds, numbered data messages, 64 KiB size limit, paths for files, 256 MiB disk size, 64 KiB pieces, results over time sent one by one.
- The rule "Messages are not saved to disk" was removed. Usefulness scores were removed from all READMEs.

## Still to decide (ask Ava one at a time)

1. Message format, the rest: the encoding (how data becomes bytes), where shared data types live, and the reply when a receiver can't do the job (for example, the file is missing).
2. Messages kept for a receiver that never comes back: they stay in memory forever now.
3. What happens to a message after red.
4. Who starts crates. process-watchdog's and crash-reporter's READMEs still rely on systemd.
5. Wiring (README "Open").

## For this PC session (Ava asked)

- todo-list copied calendar's iCalendar code (commit f041bfc). The README says shared code goes into a library crate. Fix that here.

## Code state

- Done, tested, pushed: file-finder, disk-usage, trash-lister, process-lister, system-sensor, downloader, weather-fetcher. Core job only: plain Rust, no sockets yet.
- Started but not finished: file-watcher, recent-files, git-reader, notes, todo-list, calendar, contacts. Two subagents stopped at the usage limit. Their work is pushed. All 7 build and their tests pass (checked at the end of the cloud session), but nobody has checked them against their READMEs yet.
- Not started (19 tier-0 crates): they need systemd or D-Bus services, hardware, a desktop or accounts that the cloud machine did not have. They may be buildable on the PC.
- `ring` (via rustls, in downloader and weather-fetcher) compiles C and assembly. The pure-Rust alternative was not checked.
- `tools/tier-check/`: checks tiers.md. Run `cd tools/tier-check && cargo run --release -- ../../tiers.md`.
- `prototypes/socket-helper/`: working prototype of sockets, hellos and keep until done (28 tests). Its message format is temporary and does not match the README yet (it is older).
- Benchmarks and results: `benchmarks/`. Newest: `parallel-sockets/`, and socket sizes 64 B to 1 MiB in `ipc/RESULTS.md`.
