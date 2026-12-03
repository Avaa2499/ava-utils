# au-core

Library crate (shared code, not a tool). The helper library every crate runs on. A crate only sees `ctx`; everything else here happens around it.

The rules themselves live in the [architecture doc](../../../docs/architecture.md). This file only lists what au-core is responsible for, so nothing is described twice.

- **Used by:** every crate, `au` and the GUI.

## What it does

1. **The door:** reads a message, calls the crate's `run(request, ctx)`, sends back the `Response` or `Error`. ([Declarations](../../../docs/architecture.md#declarations))
2. **`ctx`:** `progress()`, settings (config and flow values), the crate's log, its data folder, `emit()` for results over time, `stopping()`, and `job_id()`. `TestCtx` records all of it for tests. `manifest-example.toml` is the template for every crate's manifest.
3. **Sockets and messages:** one socket per crate, hello (with build id), data, received, still working, done, goodbye; numbering, the size limit, 64 KiB pieces, results kept in memory or written to a file past the disk size. ([Running](../../../docs/architecture.md#running), [Messages](../../../docs/architecture.md#messages))
4. **Keep until done:** holds each sent message until "done", sends "still working" only on real progress, raises yellow, orange and red, resends after a receiver restarts.
5. **Starting and restarting:** the alive lock and restart lock, starting a needed crate, restarting a crashed neighbour with the 1, 2, 4, 8 s waits, the crash file, giving up after 5 crashes in 10 minutes. ([Running](../../../docs/architecture.md#running))
6. **Auto-eject and goodbye:** exits an unused crate after the set time (never a listener, never with work in hand).
7. **Logs:** the crate's own log in 15 × 1 MiB pieces, the journald copy when present, logging a crash on restart. ([Logs](../../../docs/architecture.md#logs))
8. **Flows:** reads the flows a crate starts, attaches the route, passes each parcel to its next stop, checks branches. ([Wiring](../../../docs/architecture.md#wiring))
9. **Upgrades:** stops taking jobs, finishes within the limit, says goodbye. ([Upgrades](../../../docs/architecture.md#upgrades))
10. **Other devices (later):** forwards anything addressed `device:crate`. ([Other devices](../../../docs/roadmap.md#later-other-devices))

## Rules

- A crate never touches sockets, locks or other crates directly; only through `ctx` and `run`.
- au-core works the same on Linux and Windows, and with or without systemd.
- A change here is tested against every crate and every chain of crates.
