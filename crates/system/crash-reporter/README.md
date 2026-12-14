# crash-reporter

Turns a crash into one readable report: what crashed, when, the log lines just before it, and how often it has happened.

- **Depends on:** process-watchdog, log-reader (tier 2).
- **Depended by:** notifier.
- **Rules:**
  - One report per crash. Repeats of the same crash are counted on one report, never new ones.
  - It reads the crash details the system keeps and attaches the log lines from around that time. Its own source is the kernel's crash messages and the core dumps the system saves; systemd-coredump is a second source when present. The report is the same either way.
  - It is triggered by process-watchdog's crash signal. The plan also lets a connected neighbour report a stopped "still alive" signal through the helper library. See [Feedback arrows](../../../docs/crates.md#feedback-arrows). Log lines never trigger a report.
  - It reads crate log times with or without milliseconds.
  - It never sends a report outside the machine.
