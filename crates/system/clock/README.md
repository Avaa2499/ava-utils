# clock

Makes things happen at set times.

- **Depends on:** nothing (tier 0).
- **Depended by:** threshold-watcher.
- **Rules:**
  - Takes: a schedule ("every day at 08:00", "every 5 minutes", "once at 15:30 tomorrow"), or "list" / "remove".
  - Gives: a tick when each time arrives.
  - How: its own timer, no systemd. clock is a listener, so it is never auto-ejected. It keeps its schedules in its own file, so they survive reboots. It sleeps until the next due time and never checks on a loop. After the machine sleeps or the clock changes, it works out the next due time again; "08:00" always means 08:00 on the wall clock.
  - Missed runs (due while the machine was off or clock wasn't running): each schedule says what happens when clock starts again: fire once, fire every missed run, or skip. Default: skip.
  - Listing: "list" shows clock's own schedules with their last result, passed or failed; "failed" filters to the ones that failed last run.
  - Note: it is the only crate that makes anything happen on its own, so most scheduled work starts here.
