# calendar

Reads calendar events, or adds one.

- **Depends on:** nothing (tier 0).
- **Depended by:** threshold-watcher.
- **Rules:**
  - Takes: "events between these dates", or a new event (title, time, place).
  - Gives: a list of events, or the new event added.
  - Reads and writes standard calendar data (iCalendar), a local file or an online calendar (CalDAV).
  - It never deletes or moves events unless asked.
  - Reminders are not its job; threshold-watcher does them.
