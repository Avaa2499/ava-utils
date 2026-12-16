# Roadmap

What is built and what is planned. The order to work in is [TODO.md](../TODO.md). Fix the docs and the safety and correctness items first. Add no new features or content until then: no new crates, commands, settings, options or GUI elements. A change that a bug or stability needs is a bugfix, not a feature, even when it needs a new crate.

## Built (2026-12-05)

- **51 of the 88 crates** in [crates.md](crates.md), each written fresh, running as its own process through the program: `ava-utils <crate> <command> [arguments]` starts the crate if needed, sends the job over its socket and prints the reply. It asks `Run? [y/N]` only for permanent deletes. 881 tests.
- **The runtime:** messages and hello with build id, the two locks, results over time, "still working" with yellow/orange/red, stopping a job when the visitor leaves, crash restarts (1/2/4/8 s, 5 in 10 minutes), the panic hook, log rotation, and big results in 64 KiB pieces or as a temp file path. The visitor sends the job again after it restarts the crate. Section by section in [architecture.md](architecture.md).
- **The GUI** (`ava-utils gui`): the crate list, running commands with a yes only for permanent deletes, saved choices, and Logs. Steps 1–4 of [gui.md](gui.md).

## Not built yet

- **37 crates:** screen-capturer, mic-recorder, mail-fetcher, mail-sender, hotkey-listener, power-control, face-finder, transcriber, song-identifier, text-embedder, summariser, face-grouper, updater, visualiser, subtitle-sync, translator, chapter-maker, music-info, tagger, people, dedupe-planner, storage-report, mail-sorter, expense-log, warranty-tracker, speaker-splitter, voice-identifier, threshold-watcher, catalog, document-index, photo-albums, text-to-speech, meeting-notes, searcher, notifier, recommender, playlist-maker.
- **Runtime:** the name `au` and its commands (list, status, enable, disable, check, help, `au log`, tab completion); flows; auto-eject; start at login; crate-to-crate connections; the "still alive" signal and reports from connected neighbours; recovery from the crate's saved job without a resend; red going to crash-reporter; upgrades; journald; the install check of manifests against code. See [Architecture](architecture.md) for the runtime plans.
- **GUI:** Approvals, Flows and Enable/Disable, which wait on the runtime (step 5 of [gui.md](gui.md)). Separate argument fields wait for manifests to describe arguments.

Windows support is out of scope permanently.

## Later: other devices

- Far in the future and put aside for a long while. The rules below only keep the door open.
- Each device runs its own ava-utils. A flow names a crate on another device as `device:crate` (e.g. `phone:notifier`); a plain name means this device. Device names are given when pairing. The helper library forwards anything with a device part.
- Devices trust each other by paired keys. Each device has its own key pair. Pairing shows a short code or QR on one device that the user confirms on the other. Only paired devices can connect, all traffic between them is encrypted, and a device can be unpaired at any time.
- Devices reach each other directly over a network they share: found on the home network, or by an address set in config. Away from home, a VPN the user runs works the same way.
- Relaying through other au devices, for when there is no direct path, will be a separate crate, left out for now. It is always disabled by default and is only ever turned on by the user explicitly, never by anyone or anything else (including the AI or a flow).
