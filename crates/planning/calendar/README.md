# calendar

Reads calendar events, or adds one.

- **Takes:** "events between these dates", or a new event (title, time, place).
- **Gives:** a list of events, or the new event added.
- **Uses:** nothing. It is a source (tier 0).
- **Rules:** reads and writes standard calendar data (iCalendar), a local file or an online calendar (CalDAV). It never deletes or moves events unless asked. Reminders are not its job; threshold-watcher does them.
