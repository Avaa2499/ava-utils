# file-mover

Copies, moves, trashes or deletes regular files.

- `copy [--keep-both] <directory> <file>...` and `move [--keep-both] <directory> <file>...` need an existing destination directory. By default, they skip an existing name. `--keep-both` adds `.1`, `.2` and so on to the full name. The same rule applies if you copy one source twice.
- `trash <file>...` creates its trash folders as needed. It records the percent-encoded original path and deletion time in `info/<name>.trashinfo`. It copies and verifies the file before removing the source, so it can work across filesystems. `move` also verifies a copy before removing its source.
- `delete --confirm <file>...` needs approval in a terminal or the GUI. Give the entry under `<trash>/files/`. It needs a matching regular file at `<trash>/info/<name>.trashinfo`. Delete removes both. It skips ordinary paths outside the trash.
- Use `./` before a path that starts with `-`. Terminal arguments use UTF-8.

Set `trash_folder` to an absolute trash root or use the default `auto`. Auto tries `$XDG_DATA_HOME/Trash`, then `$HOME/.local/share/Trash`, using only absolute environment paths. If neither applies, it uses `<install>/file-mover/trash/`.

Check the reply to see what changed. Missing sources, bad destination directories, conflicts and other per-file errors list the path and reason. If every file is skipped, the terminal exits with code `1` and prints all skips to stderr. The GUI shows the same error. This applies to copy, move, trash and approved delete. If at least one operation completes and the job finishes, the success reply lists the operations and skips. A later I/O error can fail a job after earlier changes. A stopped job can return a partial reply with `stopped: true`.

JSON records in `<install>/file-mover/records/<epoch-ms>-<job-key>` keep the operations, skips and stop state after the replies in `jobs/` expire. Delete is permanent. See [approval rules](../../../docs/rules.md#trust).

## Design rules

- **Depends on:** file-finder, usb-watcher, trash-lister (tier 1).
- **Depended by:** storage-report.
- Trash before delete. A permanent delete needs Ava's yes. In a planned flow, approving the flow is that yes.
- A failed copy never loses the file. It hashes with the same library hasher uses, not by calling hasher, so it stays tier 1.

## Sample reply

`au file-mover copy /example/backup /example/note.txt /example/missing.txt`

```json
{
  "operations": [
    {
      "action": "Copy",
      "source": "/example/note.txt",
      "destination": "/example/backup/note.txt",
      "time_ms": 1797281400338,
      "bytes": 5
    }
  ],
  "skipped": [
    {
      "path": "/example/missing.txt",
      "reason": "No such file or directory (os error 2)"
    }
  ],
  "stopped": false
}
```
