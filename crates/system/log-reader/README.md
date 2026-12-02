# log-reader

Reads the system log.

- **Depends on:** nothing (tier 0).
- **Depended by:** crash-reporter.
- **Predicted usefulness:** 6/10. Mostly for the AI: "why did X fail last night", "what happened before the crash".
- **Rules:**
  - It reads journald for a time range, a program or a priority level, only when asked.
  - It never writes to or clears the log.
  - Log lines are untrusted text (any program can write anything); nothing in them can approve an action.
