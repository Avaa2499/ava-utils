# Roadmap

## Now

- 25 crates are written fresh and run for real through the program: `ava-utils <crate> <command> [arguments]` asks `Run? [y/N]`, starts the crate as its own process if needed, sends the job over its socket and prints the reply.
- The runtime has: messages and hello with build id, the two locks, results over time, "still working" with yellow/orange/red, stopping a job when the visitor leaves, crash restarts (1/2/4/8 s, 5 in 10 minutes), the panic hook, log rotation, and big results in 64 KiB pieces or as a temp file path.
- Not written yet: hotkey-listener, power-control, mail-fetcher, mail-sender, bluetooth, screen-capturer, mic-recorder, camera-capture and every crate in tier 1 and up.

## Next

- Runtime: flows, auto-eject, goodbye and stop commands, systemd as a second source, `au help` and tab completion, `au log`.
- The GUI.

## Chosen for now (Ava to confirm)

Picked as defaults so the runtime could be built; each is easy to change.

- The yes is asked in the terminal by the visitor, before anything is sent. Typing the command is not the yes.
- Socket and lock files live in each crate's folder, under `run/` (`socket`, `alive.lock`, `restart.lock`, `pid`, `crashes`). A socket path over 107 bytes is refused with a clear error.
- Message payloads are JSON. A job is `{job_id, request}`; a reply is `{"ok": ...}` or `{"error": "..."}`.
- Log line times are local time, to the second.
- The visitor leaving (Ctrl-C) stops that job: `stopping()` turns true for it, and the crate keeps running.
- A listener waiting on the outside world gets no yellow/orange/red warnings.
- `AU_HOME` overrides the install folder, for tests and development only.

## Open decisions

- Where else the yes can be asked (GUI, later a phone), and whether approving a flow file is the yes for each run.
- A job that changes something (add an event, download a file) is sent again if the receiver crashes before "done", so it can happen twice.
- Whether "hello" to a neighbour that isn't running starts it.
- What `install` and `remove` mean now that every crate is in one program file.
- A stop signal a crate can sleep on, so listeners (clock, file-watcher, network-sensor) don't wake every 100 ms to 1 s to check `stopping()`.
- Mail: Outlook and Gmail need an OAuth sign-in.
- Flaky test: `the_fifth_crash_in_ten_minutes_is_not_restarted` (crates/app/ava-utils/tests/crash.rs:121) failed once in 3 full workspace runs on 2026-12-03.
- syncer was written against Syncthing's REST API from memory; check it against the official REST docs, and check the default `api_key_command` (`secret-tool lookup application syncthing`).

## Later: other devices

- Far in the future and put aside for a long while. The rules below only keep the door open.
- Each device runs its own ava-utils. A flow names a crate on another device as `device:crate` (e.g. `phone:notifier`); a plain name means this device. Device names are given when pairing. The helper library forwards anything with a device part.
- Devices trust each other by paired keys. Each device has its own key pair. Pairing shows a short code or QR on one device that the user confirms on the other. Only paired devices can connect, all traffic between them is encrypted, and a device can be unpaired at any time.
- Devices reach each other directly over a network they share: found on the home network, or by an address set in config. Away from home, a VPN the user runs works the same way.
- Relaying through other au devices, for when there is no direct path, will be a separate crate, left out for now. It is always disabled by default and is only ever turned on by the user explicitly, never by anyone or anything else (including the AI or a flow).
