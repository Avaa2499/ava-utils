# Roadmap

## Now

- 34 crates are written fresh and run for real through the program: `ava-utils <crate> <command> [arguments]` asks `Run? [y/N]`, starts the crate as its own process if needed, sends the job over its socket and prints the reply.
- The runtime has: messages and hello with build id, the two locks, results over time, "still working" with yellow/orange/red, stopping a job when the visitor leaves, crash restarts (1/2/4/8 s, 5 in 10 minutes), the panic hook, log rotation, and big results in 64 KiB pieces or as a temp file path.
- Not written yet: hotkey-listener, power-control, mail-fetcher, mail-sender, bluetooth, screen-capturer, mic-recorder, camera-capture and every crate in tier 1 and up except hasher, metadata-probe, mail-parser, process-watchdog, text-extractor, compression, file-mover, bulk-renamer and update-checker.

## Next

- Runtime: flows, auto-eject, goodbye and stop commands, systemd as a second source, `au help` and tab completion, `au log`.
- The GUI: [plan](gui.md).

## Open questions

Every open question, including the runtime defaults to confirm, is in [openquestions.md](../openquestions.md).

## Later: other devices

- Far in the future and put aside for a long while. The rules below only keep the door open.
- Each device runs its own ava-utils. A flow names a crate on another device as `device:crate` (e.g. `phone:notifier`); a plain name means this device. Device names are given when pairing. The helper library forwards anything with a device part.
- Devices trust each other by paired keys. Each device has its own key pair. Pairing shows a short code or QR on one device that the user confirms on the other. Only paired devices can connect, all traffic between them is encrypted, and a device can be unpaired at any time.
- Devices reach each other directly over a network they share: found on the home network, or by an address set in config. Away from home, a VPN the user runs works the same way.
- Relaying through other au devices, for when there is no direct path, will be a separate crate, left out for now. It is always disabled by default and is only ever turned on by the user explicitly, never by anyone or anything else (including the AI or a flow).
