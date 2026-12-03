# log-reader

Reads the system log.

- **Depends on:** nothing (tier 0).
- **Depended by:** crash-reporter.
- **Rules:**
  - It reads the system log for a time range, a program or a priority level, only when asked. Its own sources are the kernel log and the log files in /var/log; journald is a second source when present. The lines it gives are the same either way.
  - It never writes to or clears the log.
  - Log lines are untrusted text (any program can write anything); nothing in them can approve an action.
