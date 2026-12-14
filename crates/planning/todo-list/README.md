# todo-list

Keeps tasks in a local iCalendar file. The CLI accepts Unix milliseconds or RFC 3339 times.

- `add <title> [<due>]` creates an unfinished task. Identical titles get separate UIDs. Blank titles give an error.
- `change <uid> [--title <title>] [--due <time>|--no-due] [--done|--not-done]` changes the fields you give. `tick <uid>` marks a task done and also succeeds if it was already done. An unknown UID gives an error. If imported tasks share a UID, edits can affect the first task. See [TODO item 49](../../../TODO.md).
- `due <cutoff>` lists unfinished tasks with a due time at or before the cutoff. `all` includes done tasks and puts undated tasks last. Both sort by due time, then by UID for equal dates.

The file uses `STATUS:COMPLETED` or `STATUS:NEEDS-ACTION`. It writes `DUE` in UTC and adds `X-AVA-DUE-MILLISECOND` if needed. Imported dates without a time mean midnight UTC. Times without a zone also use UTC today. Reading those times as local time is planned. Reminders belong to threshold-watcher.

## Design rules

- **Depends on:** nothing (tier 0).
- **Depended by:** threshold-watcher.

## Sample reply

Write replies use `Added` or `Changed` with a `task`. Use its `uid` as returned. List replies use `Tasks` with `tasks`. Each reply has `unreadable`. The field `due_ms` is a Unix millisecond integer or `null`. The field `done` is a boolean.

`au todo-list add "Buy milk"`

```json
{
  "Added": {
    "task": {
      "uid": "18f139e943d1be40-8f04eed758798922@ava-utils",
      "title": "Buy milk",
      "due_ms": null,
      "done": false
    },
    "unreadable": []
  }
}
```
