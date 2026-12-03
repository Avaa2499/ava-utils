# process-watchdog

Notices when a program crashes, or uses more than its share of the machine over time.

- **Depends on:** process-lister, system-sensor (tier 1).
- **Depended by:** crash-reporter.
- **Rules:**
  - Crashes come from the system, never guessed from processes vanishing: the kernel's crash messages and core dumps, and for crates the helper library's own crash records. systemd unit failures are a second source when present; the result is the same without them.
  - Usage is scored as resources × time over a rolling window (default 24 hours): CPU-hours and memory GB-hours, per program name rather than per pid, so restarts don't reset it. A program at 10% CPU all day scores 2.4 CPU-hours and is flagged; a build at 90% for 5 minutes scores 0.075 and is not.
  - The flag threshold is a rule the user sets, and programs can be marked as expected (e.g. a game, a render). It reports and never kills anything.
  - It works from readings it is handed; taking them repeatedly is the wiring's job (clock → process-lister + system-sensor).
