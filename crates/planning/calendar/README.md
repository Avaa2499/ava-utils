# calendar

Reads and adds events in a local iCalendar file. The two commands accept Unix milliseconds or RFC 3339 times.

- `between <from> <to>` requires `from < to`. An event with duration must overlap the range. An event that only touches either boundary is excluded. A zero-length event at `from` is included, while one at `to` is excluded.
- `add <title> <start> [<end>] [--place <place>]` needs a title with non-whitespace text. Give whole-second times. If you give an end, put it before `--place` and after the start time. With no end, the event has zero length. Each add gets a new UID, even for identical events. Add creates missing parent folders and escapes the title and place in `SUMMARY` and `LOCATION`.

Times in the file without a zone are read as UTC today. Reading them as local time and expanding repeating events are planned. Reminders belong to threshold-watcher.

## Design rules

- **Depends on:** nothing (tier 0).
- **Depended by:** threshold-watcher.
- It never deletes or moves events unless asked.

## Sample reply

`between` returns `Events` with `events` and `skipped`. `add` returns the event under `Added`.

`au calendar add Lunch 1797256800000 --place Cafe`

```json
{
  "Added": {
    "uid": "18f139e94365bde7-c6395d5e97a8a37a@ava-utils",
    "title": "Lunch",
    "start_ms": 1797256800000,
    "end_ms": 1797256800000,
    "place": "Cafe"
  }
}
```
