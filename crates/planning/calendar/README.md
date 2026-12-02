# calendar

Reads calendar events, or adds one.

- **Depends on:** nothing (tier 0).
- **Depended by:** threshold-watcher.
- **Predicted usefulness:** 7/10.
- **Rules:**
  - Takes: "events between these dates", or a new event (title, time, place).
  - Gives: a list of events, or the new event added.
  - reads and writes standard calendar data (iCalendar), a local file or an online calendar (CalDAV).
  - It never deletes or moves events unless asked.
  - Reminders are not its job; threshold-watcher does them.
