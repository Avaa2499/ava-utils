# clock

Makes things happen at set times.

- **Depends on:** nothing (tier 0).
- **Depended by:** threshold-watcher.
- **Predicted usefulness:** 9/10.
- **Rules:**
  - Takes: a schedule ("every day at 08:00", "every 5 minutes", "once at 15:30 tomorrow"), or "list" / "remove".
  - Gives: a tick when each time arrives.
  - How: built on systemd user timers, not its own running loop. Schedules survive reboots and need no process kept running, a run missed while the machine was off happens at the next boot (Persistent=true), and `systemctl --user list-timers` shows every schedule. clock only creates, lists and removes timers.
  - Listing: "list" shows every timer on the system (not only clock's own) with its last result, passed or failed; "failed" filters to the ones that failed last run.
  - Note: it is the only crate that makes anything happen on its own, so most scheduled work starts here.
