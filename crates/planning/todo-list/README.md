# todo-list

Keeps a list of tasks.

- **Depends on:** nothing (tier 0).
- **Depended by:** threshold-watcher.
- **Predicted usefulness:** 7/10.
- **Rules:**
  - Takes: a task to add (optional due date), a task to tick off or change, or "what's due".
  - Gives: tasks with due dates and done or not done.
  - tasks are stored as standard iCalendar to-dos, so they sync with the calendar's server and show on a phone.
  - Reminders are threshold-watcher's job.
