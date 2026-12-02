# file-mover

Copies, moves, trashes or deletes files.

- **Depends on:** file-finder, usb-watcher, trash-lister (tier 1).
- **Depended by:** storage-report.
- **Predicted usefulness:** 9/10. Backups, importing photos off a card, tidying downloads, emptying old trash, cleaning up duplicates.
- **Rules:**
  - Trash before delete. A permanent delete needs the user's yes every time; the AI or a schedule can only trash.
  - It never overwrites an existing file without asking; it keeps both or skips, per rule.
  - A copy is verified by hash before a move removes the original, so a failed copy never loses the file. It hashes with the same library hasher uses, not by calling hasher, so it stays tier 1.
  - It keeps a record of what it did (what, from where, to where, when), so anything can be undone and storage-report can show what was freed.
