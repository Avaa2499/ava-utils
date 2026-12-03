# Roadmap

## Now

- The 15 existing crates have the new shape (`Request`, `Response`, `Error`, `run(request, ctx)`, `manifest.toml`), but much of their inside is still old code. Next they are written fresh from their own README and [architecture.md](architecture.md), with only the commands Ava asks for.

## Next

- The au-core runtime: sockets, messages, the two locks, "still working", logs, flows. Until it exists, crates only run in tests.

## Open decisions

- Where the yes is asked (terminal, GUI, later a phone), whether typing a command is the yes, and whether approving a flow file is the yes for each run.
- A job that changes something (add an event, download a file) is sent again if the receiver crashes before "done", so it can happen twice.
- Where socket files, lock files and the crash-count file live. A Unix socket's full path is limited to about 108 bytes.
- Log line times: add milliseconds, and say whether they are local time or UTC.
- Whether "hello" to a neighbour that isn't running starts it.
- What `install` and `remove` mean now that every crate is in one program file.

## Later: other devices

- Far in the future and put aside for a long while. The rules below only keep the door open.
- Each device runs its own ava-utils. A flow names a crate on another device as `device:crate` (e.g. `phone:notifier`); a plain name means this device. Device names are given when pairing. The helper library forwards anything with a device part.
- Devices trust each other by paired keys. Each device has its own key pair. Pairing shows a short code or QR on one device that the user confirms on the other. Only paired devices can connect, all traffic between them is encrypted, and a device can be unpaired at any time.
- Devices reach each other directly over a network they share: found on the home network, or by an address set in config. Away from home, a VPN the user runs works the same way.
- Relaying through other au devices, for when there is no direct path, will be a separate crate, left out for now. It is always disabled by default and is only ever turned on by the user explicitly, never by anyone or anything else (including the AI or a flow).
