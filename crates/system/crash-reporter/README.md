# crash-reporter

Turns a crash into one readable report: what crashed, when, the log lines just before it, and how often it has happened.

- **Depends on:** process-watchdog, log-reader (tier 2).
- **Depended by:** notifier.
- **Predicted usefulness:** 5/10. "Why did X die overnight" in one place; the AI can read the report and suggest a cause.
- **Rules:**
  - One report per crash. Repeats of the same crash are counted on one report, never new ones.
  - It reads the crash details the system keeps (systemd-coredump) and attaches the log lines from around that time.
  - It is triggered only by process-watchdog's crash signal and by error reports from the helper library (a crate stopped sending "still working"; a declared feedback arrow, see tiers.md). Never by log lines, so nothing it or notifier logs can start a new report.
  - It never sends a report outside the machine.
