# todo-list

Keeps a list of tasks.

- **Depends on:** nothing (tier 0).
- **Depended by:** threshold-watcher.
- **Rules:**
  - Takes: a task to add (optional due date), a task to tick off or change, or "what's due".
  - Gives: tasks with due dates and done or not done.
  - Tasks are stored as standard iCalendar to-dos, so they sync with the calendar's server and show on a phone.
  - Reminders are threshold-watcher's job.
