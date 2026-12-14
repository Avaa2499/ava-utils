# file-mover

Copies, moves, trashes or deletes files.

- **Depends on:** file-finder, usb-watcher, trash-lister (tier 1).
- **Depended by:** storage-report.
- **Rules:**
  - Trash before delete. `delete --confirm` also needs a yes in a terminal or in the GUI. The AI or a schedule can only trash.
  - If a destination already exists, it skips the file or keeps both.
  - A copy is verified by hash before a move removes the original, so a failed copy never loses the file. It hashes with the same library hasher uses, not by calling hasher, so it stays tier 1.
  - It keeps a record of what it did (what, from where, to where, when), so anything can be undone and storage-report can show what was freed.
