# todo-list

Keeps a list of tasks.

- **Depends on:** nothing (tier 0).
- **Depended by:** threshold-watcher.
- **Rules:**
  - Takes: a task to add (optional due date), a task to tick off or change, "what's due", or "all tasks".
  - Gives: tasks with due dates and done or not done.
  - Tasks are stored as standard iCalendar to-dos, in a local file.
  - Reminders are threshold-watcher's job.
  - Planned: read times without a zone as local time. Today those times are read as UTC.
