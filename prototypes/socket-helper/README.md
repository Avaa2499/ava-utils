# socket-helper (PROTOTYPE)

**This is a prototype.** It tries out the talking part of the shared helper
library described in the root README ("Running"). It is not a crate of the
toolbox, it is not in the root workspace, and its API will change.

**The message format is TEMPORARY.** It is a stand-in until the real format is
decided. See `src/wire.rs`.

## What it does

A `Node` is one crate's talking part. Nothing in it assumes the crate is a
process: several nodes can live in one process (the tests do that).

1. **Socket file.** On start a node makes `<base_dir>/<name>.sock`. Default
   base folder: `$XDG_RUNTIME_DIR/ava-utils/` (`Config::base_dir` changes it).
   A stale socket file left by a crash is removed first; if a live crate
   answers on it, start fails.
2. **Hellos.** Then it says hello to the crates it uses (`Config::uses`) and
   to the crates that use it (`Config::used_by`).
3. **One connection per pair.** The user always opens the connection: on
   start a node connects to each crate it uses that is alive, and tells each
   crate that uses it "I exist", so those connect to it. Connecting is
   serialised per node, so a same-moment start still gives one connection.
4. **Push.** `Node::send` writes new output at once to every crate that uses
   this one and is connected. Receivers get it from `Node::recv_timeout`.
5. **Keep until done.** The sender keeps each message until the receiver
   says "done" (`Incoming::done`). The receiver replies "received" at once and
   "still working" every `still_working_every` until done.
6. **Warnings.** Missed "still working": yellow, orange, then red, delivered
   to the sink (`Config::sink`) as `Event::Warning`. A logging crate and
   crash-reporter would plug in there.
7. **Crash.** A dead receiver's socket is closed by the kernel; the sender
   sees a 0-byte read at once, keeps what was not done, and sends it again
   when the receiver connects again. Output made while a receiver is not
   connected is not held for it.
8. All timings are in `Timings`, so tests run in milliseconds.

## Run the tests

```sh
cargo test
```

`src/bin/socket-helper-peer.rs` is a test peer: one node in its own process,
so the tests can kill it with SIGKILL.

## Choices made for the prototype

- A user knows the crate it uses is a new instance (restarted) by an instance
  id in its "I exist" hello, and then replaces the old connection even if it
  has not yet read the close of the old one.
- "I exist" is answered once the user has acted on it, so a node's start
  returns after every live user had its chance to connect.
- Warning thresholds count silence since the last sign of life ("received"
  or "still working") for that message, plus a small `grace` (default 1 s),
  because with the defaults yellow (10 s) equals the "still working" interval.
- A new "still working" after a warning resets the level.
- No warnings while the receiver is not connected (it is known to be gone).
- Dropping an `Incoming` without `done` stops "still working" but never says
  "done", so the sender warns.
- A connection from a crate not listed in `used_by` is closed.
- A second live copy of a crate (same socket file) is refused.
- One thread per connection and one per unfinished incoming message.

## Not in this prototype

Who starts or restarts crates, crash loops, routing for a goal, the real
message format, reading `tiers.md`, a thread mode.
